"""One private, cancellable playback timeline per connection."""

import asyncio
import base64
from contextlib import aclosing
from .conversation import Conversation, ServiceError, AZURE_VOICE
from .echo import Reference
from .gaming import Gaming
import time
from dataclasses import asdict, replace
from datetime import datetime

import numpy as np

from . import VERSION
from .speech import conversational, expressive, lively
from .routing import RANK, Request, capabilities, label


class Expired(Exception):
    pass


from .listen import Gate, wake
from .speech import SCENES, STATES, Mood, Profile, normalize


def local_reply(text):
    """Deliberately narrow offline dialog. No tool execution."""
    s = text.casefold()
    if "врем" in s or "который час" in s:
        return datetime.now().strftime("Сейчас %H:%M.")
    if "привет" in s:
        return "Привет! Как у тебя сегодня дела?"
    if "слыш" in s:
        return "Да, слышу тебя. Проверим ещё одну фразу?"
    if "устал" in s:
        return "Давай немного отдохнём. Я рядом."
    if "повтори" in s:
        return s.split("повтори", 1)[1].strip() or "Что повторить?"
    return "Я услышала. В тестовом режиме могу сказать время или повторить фразу."


class Session:
    def __init__(self, host, send):
        self.host, self.send = host, send
        self.conversation = Conversation()
        factory = getattr(host, "local_provider_factory", None)
        if factory:
            self.conversation.engine = factory()
        self.head = 0
        self.spec = None
        self.gaming = Gaming()
        self.echo = Reference()
        self.partial = None
        self.profile, self.mood = Profile(), Mood()
        self.dictionary = {}
        self.gen = self.serial = self.played = 0
        self.active = self.listener = None
        self.q = []
        self.current = None
        self.quality = "balanced"
        self.provider = "baya"
        self.ready = asyncio.Event()
        self.ready.set()
        self.ack = asyncio.Event()
        self.pending = {}
        self.closed = False
        self.playback_lock = asyncio.Lock()
        self.last = 0

    async def emit(self, event, **data):
        if not self.closed:
            await asyncio.wait_for(
                self.send(dict(event=event, generation=self.gen, **data)), 5
            )

    async def cancel(self, why="cancel"):
        async with self.playback_lock:
            self.q.clear()
            await self._interrupt(why)

    async def _interrupt(self, why):
        self.gen += 1
        self.ready.set()
        self.ack.set()
        task, self.active = self.active, None
        if task:
            task.cancel()
            await asyncio.gather(task, return_exceptions=True)
        self.pending.clear()
        self.echo.finish()
        await self.emit(
            "stop",
            reason=why,
            played=self.played + self.head,
            partialSamples=self.head,
            lastPhrase=self.last,
            **(self.current.meta() if self.current else {}),
        )
        self.current = None
        self.head = self.played = self.last = 0

    def _kick(self):
        if self.q and not self.active and not self.closed:
            self.active = asyncio.create_task(self.pump())

    async def cancel_group(self, game, group):
        pair = label(game), label(group)
        async with self.playback_lock:
            self.q[:] = [r for r in self.q if (r.game, r.group) != pair]
            if self.current and (self.current.game, self.current.group) == pair:
                await self._interrupt("group")
                self._kick()
            await self.emit("cancelledGroup", gameSession=game, group=group)

    async def enqueue(self, text, scene="chat", *, answer=False, **options):
        if scene not in SCENES:
            raise ValueError("context")
        req = Request.make(
            normalize(text, self.dictionary),
            self.profile,
            scene,
            self.provider,
            self.quality,
            **options,
        )
        if answer:
            req = replace(req, answer=True)
            if self.conversation.mode == "premium":
                req = replace(req, provider="azure", quality="premium")
        async with self.playback_lock:
            if self.closed:
                return
            reason = self.gaming.admit(req)
            if reason:
                await self.emit("dropped", reason=reason, **req.meta())
                return
            if len(self.q) >= 8:
                if req.priority != "high" or self.q[-1].priority == "high":
                    raise ValueError("queue")
                dropped = self.q.pop()
                await self.emit("dropped", reason="capacity", **dropped.meta())
            if (
                req.priority == "high"
                and self.current
                and self.current.priority != "high"
            ):
                await self._interrupt("priority")
            self.q.append(req)
            self.q.sort(key=lambda r: RANK[r.priority])
            self._kick()

    async def pump(self):
        try:
            while self.q:
                req = self.current = self.q.pop(0)
                self.head = self.played = self.last = 0
                try:
                    await self.play(req)
                except Expired:
                    await self.emit("dropped", reason="expired", **req.meta())
                self.current = None
        except Exception as exc:
            self.gen += 1
            self.pending.clear()
            self.head = 0
            self.q.clear()
            self.ready.set()
            self.current = None
            self.active = None
            self.echo.finish()
            reason = (
                "budget"
                if isinstance(exc, ServiceError) and str(exc) == "budget"
                else type(exc).__name__
            )
            await self.emit("stop", reason=reason)
        finally:
            if self.active is asyncio.current_task():
                self.active = None

    async def play(self, req):
        started = time.monotonic()
        if req.remaining() <= 0:
            raise Expired()
        await self.emit("synthesis", **req.meta())
        first = True
        async with aclosing(self.phrases(req)) as source:
            async for phrase in source:
                while len(self.pending) >= 2:
                    self.ack.clear()
                    await asyncio.wait_for(self.ack.wait(), 120)
                if req.answer:
                    await self.emit("ttsStart")
                if req.provider == "azure":
                    await self.cloud_phrase(req, phrase, started)
                else:
                    await self.local_phrase(req, phrase, started, first)
                first = False
        while self.pending:
            self.ack.clear()
            await asyncio.wait_for(self.ack.wait(), 120)
        await self.emit("end", played=self.played, **req.meta())

    async def phrases(self, req):
        def plan(text):
            if req.quality == "lively" and req.provider == "baya":
                return lively(self.mood, text, req.profile, req.scene)
            if req.quality == "expressive" and req.provider == "baya":
                return expressive(self.mood, text, req.profile, req.scene)
            if req.quality == "natural" and req.provider in ("baya", "tiny"):
                return conversational(self.mood, text, req.profile, req.scene)
            return self.mood.plan(text, req.profile, req.scene)

        if req.answer and self.conversation.mode != "rules":
            async with aclosing(
                self.conversation.response(
                    req.text, getattr(self.host, "chat", None), self.emit
                )
            ) as parts:
                async for part in parts:
                    for p in plan(part):
                        yield p
        else:
            for p in plan(local_reply(req.text) if req.answer else req.text):
                yield p

    async def cloud_phrase(self, req, p, started):
        async with aclosing(self.conversation.azure(p.text, self.emit)) as stream:
            block = await anext(stream)
            await self.ready.wait()
            self.serial += 1
            ident = self.serial
            self.pending[ident] = (0, p.text)
            await self.emit(
                "phrase",
                id=ident,
                plan=dict(text=p.text, gap_ms=p.gap_ms),
                samples=None,
                mode="azure_pcm",
                identity=AZURE_VOICE,
                focus=[],
                words=[],
                readyMs=round((time.monotonic() - started) * 1000),
                **req.meta(),
            )
            count = 0
            while True:
                following = await anext(stream, None)
                await asyncio.wait_for(self.ready.wait(), 120)
                count += len(block) // 2
                if following is None:
                    self.pending[ident] = (count, p.text)
                if self.listener:
                    self.echo.feed(block)
                await self.emit(
                    "pcm",
                    id=ident,
                    data=base64.b64encode(block).decode(),
                    final=following is None,
                )
                if following is None:
                    break
                block = following
            await self.emit("boundary", id=ident, samples=count)

    async def local_phrase(self, req, phrase, started, first):
        timeout = 300 if req.provider == "serena" else 60
        # TTL is a deadline to START playback. Never cut a warning mid-word.
        # Windows may fire the asyncio timer up to one clock tick early.
        # Classify the timer we armed, not a second wall-clock reading.
        remaining = req.remaining()
        ttl_limited = first and remaining <= timeout
        timer = asyncio.timeout(remaining if ttl_limited else timeout)
        try:
            async with timer:
                await self.ready.wait()
                if hasattr(self.host, "render_request"):
                    pcm, info = await self.host.render_request(phrase, req)
                else:
                    pcm, info = await self.host.render(phrase)
                await self.ready.wait()
        except TimeoutError:
            if ttl_limited and timer.expired():
                raise Expired()
            raise
        if first and req.remaining() <= 0:
            raise Expired()
        self.serial += 1
        self.pending[self.serial] = (len(pcm) // 2, phrase.text)
        plan = asdict(phrase)
        if req.provider == "serena":
            plan = {"text": phrase.text, "gap_ms": phrase.gap_ms}
        elif info.get("actualPace"):
            plan["pace"] = info["actualPace"]
        await self.emit(
            "phrase",
            id=self.serial,
            plan=plan,
            samples=len(pcm) // 2,
            readyMs=round((time.monotonic() - started) * 1000),
            **req.meta(),
            **info,
        )
        if first and req.remaining() <= 0:
            self.pending.pop(self.serial, None)
            raise Expired()
        if self.listener:
            self.echo.feed(pcm)
        raw = memoryview(pcm)
        for i in range(0, len(pcm), 9600):
            await asyncio.wait_for(self.ready.wait(), 120)
            if first and req.remaining() <= 0:
                self.pending.pop(self.serial, None)
                raise Expired()
            first = False
            await self.emit(
                "pcm",
                id=self.serial,
                data=base64.b64encode(raw[i : i + 9600]).decode(),
            )
        await self.emit("boundary", id=self.serial)

    async def preview(self, provider, pcm, mode):
        try:
            text = await asyncio.wait_for(self.host.decode(provider, pcm), 8)
            if text and (mode != "wake" or wake(text)):
                await self.emit("partial", text=text)
        except Exception:
            pass  # A missed speculative prefix must not suppress the final.

    async def clear_spec(self):
        if self.spec:
            _, task = self.spec
            self.spec = None
            task.cancel()
            await asyncio.gather(task, return_exceptions=True)

    async def recognize_final(self, name, pcm):
        try:
            if self.spec and pcm == self.spec[0]:
                try:
                    return await asyncio.wait_for(self.spec[1], 8), True
                except Exception:
                    pass
            return await asyncio.wait_for(self.host.decode(name, pcm), 20), False
        finally:
            await self.clear_spec()

    async def stop_preview(self):
        if self.partial:
            self.partial.cancel()
            await asyncio.gather(self.partial, return_exceptions=True)
            self.partial = None

    async def unlisten(self):
        task, self.listener = self.listener, None
        if task:
            task.cancel()
            await asyncio.gather(task, return_exceptions=True)
            self.frames = None
            await self.emit("listening", on=False)

    async def listen(self, frames, name, mode, threshold, dialog, duplex):
        try:
            gate = await asyncio.to_thread(Gate, threshold, mode == "ptt")
            await self.emit("listening", on=True, provider=name)
            while True:
                data = await asyncio.wait_for(frames.get(), 30)
                if data is None:
                    events = [("final", gate.flush())]
                else:
                    if self.pending and not duplex and mode != "ptt":
                        data = bytes(len(data))
                    elif duplex and mode != "ptt":
                        data = self.echo.guard(data, bool(self.pending))
                    events = gate.feed(data)
                    if events or frames.qsize() % 5 == 0:
                        await self.emit(
                            "level",
                            rms=float(
                                np.mean(np.frombuffer(data, "<i2").astype("f") ** 2)
                                ** 0.5
                                / 32768
                            ),
                        )
                for kind, pcm in events:
                    if kind == "start":
                        if self.active and mode != "wake":
                            await self.cancel("interrupt")
                        await self.emit("speechStart")
                    elif pcm:
                        if kind == "candidate":
                            await self.clear_spec()
                            if (
                                name in ("giga", "zip")
                                and frames.qsize() <= 2
                                and len(pcm) < 160000
                                and (not self.partial or self.partial.done())
                            ):
                                self.spec = (
                                    pcm,
                                    asyncio.create_task(self.host.decode(name, pcm)),
                                )
                            continue
                        if kind == "partial":
                            if (
                                frames.qsize() <= 4
                                and len(pcm) <= 160000
                                and (not self.partial or self.partial.done())
                            ):
                                self.partial = asyncio.create_task(
                                    self.preview(name, pcm, mode)
                                )
                            continue
                        await self.emit("endpoint")
                        await self.stop_preview()
                        start = time.monotonic()
                        text, reused = await self.recognize_final(name, pcm)
                        match = wake(text)
                        await self.emit(
                            "speechEnd",
                            reused=reused,
                            decodeMs=round((time.monotonic() - start) * 1000),
                        )
                        if not text or (mode == "wake" and not match):
                            continue
                        if match:
                            if self.active:
                                await self.cancel("interrupt")
                            text = text[match.end() :]
                            await self.emit("wake")
                        await self.emit("final", text=text)
                        if dialog:
                            if text:
                                await self.enqueue(text, answer=True, source="dialogue")
                            else:
                                await self.enqueue("Слушаю.")
                if data is None:
                    break
        except Exception as exc:
            await self.emit("error", code="ASR_" + type(exc).__name__)
        finally:
            await self.stop_preview()
            await self.clear_spec()
            self.echo.clear()
            if self.listener is asyncio.current_task():
                self.listener = self.frames = None
                await self.emit("listening", on=False)

    async def dispatch(self, m):
        op = m["op"]
        if op == "conversation":
            if self.active or self.listener or self.q:
                raise ValueError("busy")
            if self.quality == "offline" and m["mode"] in ("balanced", "premium"):
                raise ValueError("offline")
            self.conversation.setup(m, getattr(self.host, "chat", None))
            await self.emit(
                "conversation",
                mode=self.conversation.mode,
                usedMicros=self.conversation.used,
            )
        elif op == "ask":
            await self.enqueue(m["text"], answer=True, source="dialogue")
        elif op == "forget":
            await self.cancel("forget")
            self.conversation.history.clear()
        elif op == "gaming":
            if type(m["enabled"]) != bool or self.provider != "baya":
                raise ValueError("gaming")
            self.gaming.enabled = m["enabled"]
            self.quality = "fast" if m["enabled"] else "balanced"
            await self.emit(
                "route",
                provider=self.provider,
                quality=self.quality,
                gaming=m["enabled"],
            )
        elif op == "speak":
            await self.enqueue(
                m["text"],
                m.get("context", "chat"),
                **{
                    k: m[k]
                    for k in (
                        "priority",
                        "source",
                        "gameSession",
                        "group",
                        "ttlMs",
                        "emotion",
                    )
                    if k in m
                },
            )
        elif op == "cancelGroup":
            await self.cancel_group(m["gameSession"], m["group"])
        elif op == "route":
            provider = m.get("provider", self.provider)
            quality = m["quality"]
            routes = capabilities(self.host)
            if provider not in routes or quality not in routes[provider]["modes"]:
                await self.emit("error", code="route_unavailable")
                return
            if provider != self.provider and m.get("confirmVoice") is not True:
                await self.emit("error", code="identity_confirmation_required")
                return
            if quality == "offline" and self.conversation.key:
                await self.emit("error", code="disable_cloud_first")
                return
            # Switch provider and saved delivery together, including during listening.
            applied = {}
            if "settings" in m:
                settings = m["settings"]
                if not isinstance(settings, dict) or settings.keys() != asdict(Profile()).keys():
                    raise ValueError("full profile required")
                profile = Profile(**settings)
                if profile.focus and not routes[provider]["wordFocus"]:
                    await self.emit("error", code="alignment_unavailable")
                    return
                self.profile = profile
                applied["settings"] = asdict(profile)
            self.gaming.enabled = False
            self.provider, self.quality = provider, quality
            await self.emit(
                "route",
                provider=provider,
                quality=quality,
                identity=routes[provider]["identity"],
                **applied,
            )
        elif op == "cancel":
            await self.cancel()
        elif op == "pause":
            if self.active:
                self.ready.clear()
                await self.emit("pause")
        elif op == "resume":
            self.ready.set()
            await self.emit("resume")
        elif op == "playhead":
            if m["generation"] != self.gen:
                return
            n = m["samples"]
            if (
                not self.pending
                or next(iter(self.pending)) != m["id"]
                or type(n) != int
                or not self.head <= n <= self.pending[m["id"]][0]
            ):
                raise ValueError("cursor")
            self.head = n
            await self.emit("playhead", id=m["id"], samples=n, played=self.played + n)
        elif op == "played":
            if m["generation"] != self.gen:
                return
            if not self.pending or next(iter(self.pending)) != m["id"]:
                raise ValueError("order")
            count, text = self.pending.pop(m["id"])
            if self.current and self.current.answer:
                self.conversation.heard(text)
            if not self.pending:
                self.echo.finish()
            self.head = 0
            self.played += count
            self.last = m["id"]
            self.ack.set()
            await self.emit("spoken", text=text, id=self.last)
        elif op in ("profile", "emotion"):
            p = replace(self.profile, **m["settings"])
            if p.focus and not self.host.tts.align:
                raise ValueError("alignment unavailable")
            self.profile = p
            await self.emit("profile", settings=asdict(p))
        elif op == "dictionary":
            normalize("тест", m["entries"])
            if not isinstance(m["entries"], dict):
                raise ValueError()
            self.dictionary = m["entries"]
            await self.emit("dictionary", count=len(self.dictionary))
        elif op == "listen":
            mode = m["mode"]
            name = m["provider"]
            threshold = m.get("threshold", 0.48)
            if (
                m.get("consent") is not True
                or name not in self.host.providers
                or mode not in ("ptt", "wake", "auto")
                or not 0.1 <= threshold <= 0.95
            ):
                raise ValueError("listen")
            await self.unlisten()
            self.frames = asyncio.Queue(64)
            self.listener = asyncio.create_task(
                self.listen(
                    self.frames,
                    name,
                    mode,
                    threshold,
                    m.get("dialog") is True,
                    m.get("aec") is True,
                )
            )
        elif op == "release":
            if self.listener:
                self.frames.put_nowait(None)
        elif op == "unlisten":
            await self.unlisten()
        elif op == "capabilities":
            await self.emit(
                op,
                version=VERSION,
                voices=capabilities(self.host),
                provider=self.provider,
                quality=self.quality,
                criticalCache=bool(getattr(self.host, "cues", {})),
                voice=capabilities(self.host)[self.provider]["identity"],
                sha=capabilities(self.host)[self.provider]["sha"],
                providers=self.host.providers,
                emotions=list(STATES),
                focus=capabilities(self.host)[self.provider]["wordFocus"],
                rate=48000,
                nativeEmotions=False,
                phonemes=False,
                cloud=bool(self.conversation.key),
                auroraProvider=self.conversation.engine is not None,
                localChat=bool(getattr(self.host, "chat", None)),
                conversation=self.conversation.mode,
            )
        elif op in ("state", "health"):
            await self.emit(
                op,
                active=bool(self.active),
                paused=not self.ready.is_set(),
                queued=len(self.q),
                gaming=self.gaming.enabled,
                conversation=self.conversation.mode,
                provider=self.provider,
                quality=self.quality,
                listening=bool(self.listener),
                pending=len(self.pending),
                played=self.played + self.head,
                partialSamples=self.head,
                pendingSamples=sum(n for n, _ in self.pending.values()) - self.head,
                inputQueue=self.frames.qsize() if self.listener else 0,
            )
        else:
            raise ValueError("unknown")

    async def close(self):
        self.closed = True
        await self.unlisten()
        await self.cancel("disconnect")
        self.conversation.setup(dict(mode="rules"), None)
        if self.conversation.engine:
            try:
                await asyncio.wait_for(self.conversation.engine.aclose(), 5)
            except Exception:
                pass

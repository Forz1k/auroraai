"""One private, cancellable playback timeline per connection."""

import asyncio
import base64
import time
from dataclasses import asdict, replace
from datetime import datetime

import numpy as np

from . import VERSION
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
        self.profile, self.mood = Profile(), Mood()
        self.dictionary = {}
        self.gen = self.serial = self.played = 0
        self.active = self.listener = None
        self.q = asyncio.Queue(8)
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
            await self._cancel(why)

    async def _cancel(self, why):
        self.gen += 1
        self.ready.set()
        self.ack.set()
        task, self.active = self.active, None
        if task:
            task.cancel()
            await asyncio.gather(task, return_exceptions=True)
        self.q = asyncio.Queue(8)
        self.pending.clear()
        await self.emit("stop", reason=why, played=self.played, lastPhrase=self.last)
        self.played = self.last = 0

    async def enqueue(self, text, scene="chat"):
        async with self.playback_lock:
            if self.closed:
                return
            self._enqueue(text, scene)

    def _enqueue(self, text, scene):
        if self.q.full() or scene not in SCENES:
            raise ValueError("queue or context")
        text = normalize(text, self.dictionary)
        self.q.put_nowait((text, self.profile, scene))
        if not self.active:
            self.active = asyncio.create_task(self.pump())

    async def pump(self):
        try:
            while not self.q.empty():
                text, p, scene = self.q.get_nowait()
                self.played = self.last = 0
                started = time.monotonic()
                await self.emit("synthesis")
                for phrase in self.mood.plan(text, p, scene):
                    while len(self.pending) >= 2:
                        self.ack.clear()
                        await asyncio.wait_for(self.ack.wait(), 120)
                    await asyncio.wait_for(self.ready.wait(), 120)
                    pcm, info = await asyncio.wait_for(self.host.render(phrase), 60)
                    await asyncio.wait_for(self.ready.wait(), 120)
                    self.serial += 1
                    self.pending[self.serial] = (len(pcm) // 2, phrase.text)
                    await self.emit(
                        "phrase",
                        id=self.serial,
                        plan=asdict(phrase),
                        samples=len(pcm) // 2,
                        readyMs=round((time.monotonic() - started) * 1000),
                        **info,
                    )
                    for i in range(0, len(pcm), 9600):
                        await asyncio.wait_for(self.ready.wait(), 120)
                        await self.emit(
                            "pcm",
                            id=self.serial,
                            data=base64.b64encode(pcm[i : i + 9600]).decode(),
                        )
                    await self.emit("boundary", id=self.serial)
                while self.pending:
                    self.ack.clear()
                    await asyncio.wait_for(self.ack.wait(), 120)
                await self.emit("end", played=self.played)
        except Exception as exc:
            self.gen += 1
            self.pending.clear()
            self.q = asyncio.Queue(8)
            self.ready.set()
            self.active = None
            await self.emit("stop", reason=type(exc).__name__)
        finally:
            if self.active is asyncio.current_task():
                self.active = None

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
                        if kind == "partial" and (
                            frames.qsize() > 4 or len(pcm) > 160000
                        ):
                            continue
                        start = time.monotonic()
                        text = await asyncio.wait_for(self.host.decode(name, pcm), 20)
                        match = wake(text)
                        if kind == "partial":
                            if mode != "wake" or match:
                                await self.emit("partial", text=text)
                            continue
                        await self.emit(
                            "speechEnd",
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
                            await self.enqueue(local_reply(text) if text else "Слушаю.")
                if data is None:
                    break
        except Exception as exc:
            await self.emit("error", code="ASR_" + type(exc).__name__)
        finally:
            if self.listener is asyncio.current_task():
                self.listener = self.frames = None
                await self.emit("listening", on=False)

    async def dispatch(self, m):
        op = m["op"]
        if op == "speak":
            await self.enqueue(m["text"], m.get("context", "chat"))
        elif op == "cancel":
            await self.cancel()
        elif op == "pause":
            if self.active:
                self.ready.clear()
                await self.emit("pause")
        elif op == "resume":
            self.ready.set()
            await self.emit("resume")
        elif op == "played":
            if m["generation"] != self.gen:
                return
            if not self.pending or next(iter(self.pending)) != m["id"]:
                raise ValueError("order")
            count, text = self.pending.pop(m["id"])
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
                voice=self.host.tts.identity,
                sha=self.host.tts.sha,
                providers=self.host.providers,
                emotions=list(STATES),
                focus=bool(self.host.tts.align),
                rate=48000,
                nativeEmotions=False,
                phonemes=False,
                cloud=False,
            )
        elif op in ("state", "health"):
            await self.emit(
                op,
                active=bool(self.active),
                paused=not self.ready.is_set(),
                queued=self.q.qsize(),
                listening=bool(self.listener),
                pending=len(self.pending),
                played=self.played,
            )
        else:
            raise ValueError("unknown")

    async def close(self):
        self.closed = True
        await self.unlisten()
        await self.cancel("disconnect")

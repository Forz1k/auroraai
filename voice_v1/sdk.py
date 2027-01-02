"""Client adapter. No capture, account credentials or disk writes by default."""

import asyncio
import base64
import re
from contextlib import asynccontextmanager
from urllib.parse import urlsplit

from aiohttp import ClientSession, WSMsgType

from .session import local_reply


class Client:
    def __init__(self, ws):
        self.ws = ws
        self.epoch = 0
        self.spoken = []

    async def command(self, op, **kw):
        if op == "cancel":
            self.epoch += 1
        await self.ws.send_json(dict(op=op, **kw))

    async def speak(self, text, context="chat", **options):
        await self.command("speak", text=text, context=context, **options)

    async def cancel_group(self, game_session, group):
        await self.command("cancelGroup", gameSession=game_session, group=group)

    async def route(self, quality, provider=None, confirm_voice=False, *, settings=None):
        await self.command(
            "route",
            quality=quality,
            confirmVoice=confirm_voice,
            **({"settings": settings} if settings is not None else {}),
            **({"provider": provider} if provider else {}),
        )

    async def events(self):
        async for message in self.ws:
            if message.type != WSMsgType.TEXT:
                break
            data = message.json()
            if data["event"] == "pcm":
                data["data"] = base64.b64decode(data["data"], validate=True)
            if data["event"] == "stop":
                self.epoch += 1
            if data["event"] == "spoken":
                self.spoken = (self.spoken + [data["text"]])[-8:]
            yield data

    async def playhead(self, phrase, device_samples):
        """Actual per-phrase mono frames consumed at 48 kHz, excluding queued audio."""
        await self.command(
            "playhead",
            id=phrase["id"],
            generation=phrase["generation"],
            samples=device_samples,
        )

    async def played(self, boundary):
        await self.command(
            "played", id=boundary["id"], generation=boundary["generation"]
        )

    async def input_pcm(self, pcm):
        await self.ws.send_bytes(pcm)

    async def speak_stream(self, parts, context="chat"):
        """Supply plain text only. Keep partial words until the next boundary."""
        buf = ""
        epoch = self.epoch
        async for part in parts:
            if epoch != self.epoch:
                return
            buf += part
            if len(buf.encode()) > 8000:
                raise ValueError("stream buffer")
            while match := re.search(r"[.!?…]+\s+", buf):
                if epoch != self.epoch:
                    return
                await self.speak(buf[: match.end()].strip(), context)
                buf = buf[match.end() :]
        if buf.strip() and epoch == self.epoch:
            await self.speak(buf, context)


@asynccontextmanager
async def connect(link):
    url = urlsplit(link)
    if (
        url.scheme != "http"
        or url.hostname != "127.0.0.1"
        or not url.fragment
        or not url.port
    ):
        raise ValueError("local link required")
    async with ClientSession(trust_env=False) as http:
        async with http.ws_connect(f"ws://127.0.0.1:{url.port}/v1", heartbeat=15) as ws:
            await ws.send_str(url.fragment)
            yield Client(ws)


class Dialog:
    """Optional host-supplied streaming text LLM. No voice provider changes."""

    def __init__(self, client, *, provider=None, consent=False, turns=0):
        self.client, self.provider, self.consent, self.turns = (
            client,
            provider,
            consent,
            turns,
        )

    async def answer(self, text, mode="offline", fallback=False):
        if mode == "offline":
            await self.client.speak(local_reply(text))
            return "offline"
        if mode not in ("balanced", "live"):
            raise ValueError("mode")
        if not (self.consent is True and self.turns > 0 and self.provider):
            if fallback:
                return await self.answer(text)
            return "unavailable"
        self.turns -= 1
        try:
            async with asyncio.timeout(30):
                stream = self.provider(text, mode)
                await self.client.speak_stream(stream)
            return mode
        except (OSError, TimeoutError, RuntimeError):
            await self.client.command("cancel")
            if fallback:
                return await self.answer(text)
            return "unavailable"

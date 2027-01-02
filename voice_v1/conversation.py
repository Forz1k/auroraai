"""One private conversation per WS. Only transcript text can leave this process."""

import asyncio
import json
import re
import time
from collections import deque
from contextlib import aclosing
from xml.sax.saxutils import escape

from aiohttp import ClientSession, ClientTimeout, ClientConnectorError
from .speech import normalize

SYSTEM = "Ты Аврора. Говори о себе в женском роде, обращайся на ты. Ответь двумя короткими фразами по-русски. Без разметки и команд."
OPENAI = "https://api.openai.com/v1/chat/completions"
AZURE_VOICE = "ru-RU-SvetlanaNeural"


class ServiceError(Exception):
    pass


def secret(value):
    if not isinstance(value, str) or not re.fullmatch(r"[!-~]{12,512}", value):
        raise ValueError("credential")
    return value


async def completion(url, key, payload):
    # Retry a failed connection only. Never replay a possibly billed POST.
    for attempt in range(2):
        try:
            async with ClientSession(
                timeout=ClientTimeout(total=48, sock_read=20, connect=5),
                trust_env=False,
            ) as http:
                async with http.post(
                    url,
                    headers={"Authorization": "Bearer " + key},
                    json=payload,
                    allow_redirects=False,
                ) as response:
                    if response.status != 200:
                        raise ServiceError()
                    size = 0
                    async for line in response.content:
                        size += len(line)
                        if size > 262144:
                            raise ServiceError()
                        if not line.startswith(b"data:"):
                            continue
                        data = line[5:].strip()
                        if data == b"[DONE]":
                            return
                        choices = json.loads(data)["choices"]
                        if choices:
                            delta = choices[0]["delta"].get("content")
                            if delta:
                                yield delta
                    raise ServiceError()
        except ClientConnectorError:
            if attempt:
                raise
            await asyncio.sleep(0.2)


class Conversation:
    def __init__(self):
        self.history = deque(maxlen=10)
        self.mode = "rules"
        self.key = self.speech_key = None
        self.limit = self.used = 0
        self.region = None
        self.price = 0
        self.turn = 0
        self.engine = None

    def setup(self, m, local):
        mode = m["mode"]
        if mode not in ("rules", "local", "balanced", "premium", "aurora"):
            raise ValueError("mode")
        if mode == "aurora" and self.engine is None:
            raise ValueError("unavailable")
        if mode == "local" and local is None:
            raise ValueError("local")
        if mode in ("balanced", "premium"):
            if m.get("consentText") is not True:
                raise ValueError("text consent")
            limit = m.get("limitMicros")
            if type(limit) != int or not 1 <= limit <= 100000000:
                raise ValueError("limit")
            key = secret(m.get("key"))
            if mode == "premium":
                if m.get("confirmVoice") is not True:
                    raise ValueError("identity")
                region = m["region"]
                if not re.fullmatch("[a-z][a-z0-9]{2,30}", region):
                    raise ValueError("region")
                price = m.get("azurePerMillion")
                if type(price) != int or not 1 <= price <= 1000:
                    raise ValueError("price")
                speech = secret(m.get("speechKey"))
            self.limit = limit
        self.key = key if mode in ("balanced", "premium") else None
        self.speech_key = speech if mode == "premium" else None
        self.price = price if mode == "premium" else 0
        self.region = region if mode == "premium" else None
        # Do not silently include prior local or cloud history in a new route.
        self.mode = mode
        self.history.clear()

    def heard(self, text):
        # One assistant message per reply. Never include a queued or interrupted tail.
        if self.mode == "aurora":
            self.engine.heard(text)
            return
        if self.history and self.history[-1]["role"] == "assistant":
            last = self.history[-1]
            last["content"] = (last["content"] + " " + text)[-2400:]
        else:
            self.history.append(dict(role="assistant", content=text))

    async def hold(self, micros, emit):
        if self.used + micros > self.limit:
            raise ServiceError("budget")
        self.used += micros
        await emit(
            "cost", reserveMicros=micros, usedMicros=self.used, limitMicros=self.limit
        )

    async def response(self, question, local, emit):
        self.turn += 1
        await emit("contextStart")
        if self.mode == "aurora":
            async with aclosing(self.engine.stream(question)) as stream:
                async with aclosing(self.segments(stream, emit)) as parts:
                    async for part in parts:
                        yield part
            return
        messages = [
            dict(role="system", content=SYSTEM),
            *self.history,
            dict(role="user", content=question),
        ]
        # Leave room for the reply even with a long preceding turn on the 2K host.
        if self.mode == "local":
            while (
                len(messages) > 2
                and sum(len(m["content"].encode()) for m in messages) > 1600
            ):
                del messages[1]
                while len(messages) > 2 and messages[1]["role"] == "assistant":
                    del messages[1]
        self.history.append(messages[-1])
        prompt = json.dumps(messages, ensure_ascii=False).encode()
        if len(prompt) > 16000:
            raise ServiceError()
        if self.mode == "local":
            url, key = local.endpoint()
            payload = dict(
                model="aurora-local",
                messages=messages,
                stream=True,
                cache_prompt=True,
                temperature=0.25,
                max_tokens=108,
                seed=42,
            )
        else:
            await self.hold((len(prompt) + 512) // 4 + 1 + 2 * 256, emit)
            url, key = OPENAI, self.key
            payload = dict(
                model="gpt-5-mini",
                messages=messages,
                stream=True,
                reasoning_effort="minimal",
                max_completion_tokens=256,
                store=False,
            )
        async with aclosing(completion(url, key, payload)) as stream:
            async with aclosing(self.segments(stream, emit)) as parts:
                async for part in parts:
                    yield part

    async def segments(self, source, emit):
        queue = asyncio.Queue(64)

        async def read_stream():
            start = time.perf_counter()
            size = 0
            await emit("llmStart")
            async with asyncio.timeout(55):
                stream = source
                async for part in stream:
                    if not size:
                        await emit(
                            "firstToken",
                            ms=round(1000 * (time.perf_counter() - start), 2),
                        )
                    size += len(part)
                    if size > 2400:
                        raise ServiceError()
                    await queue.put(part)
            if not size:
                raise ServiceError()
            await emit("textComplete", turn=self.turn)

        async def producer():
            try:
                await read_stream()
            except Exception:
                await queue.put(ServiceError())
            else:
                await queue.put(None)

        task = asyncio.create_task(producer())
        buf = ""
        first = True
        try:
            while True:
                part = await queue.get()
                if part is None:
                    break
                if isinstance(part, Exception):
                    raise part
                buf += part
                while True:
                    # Prefer a complete sentence. When the first clause is already
                    # meaningful, start rendering while the model writes the rest.
                    match = re.search(r'[.!?…]+(?:[»”"])?(?=\s)', buf)
                    if not match:
                        match = re.compile(r"[,;:](?=\s)").search(
                            buf, 18 if first else 72
                        )
                    if not match:
                        break
                    first = False
                    chunk, buf = buf[: match.end()].strip(), buf[match.end() :].lstrip()
                    if chunk:
                        await emit("clause")
                        yield normalize(chunk)
            if buf.strip():
                await emit("clause")
                yield normalize(buf.strip())
        finally:
            task.cancel()
            await asyncio.gather(task, return_exceptions=True)

    async def azure(self, text, emit):
        ssml = (
            '<speak version="1.0" xml:lang="ru-RU" xmlns="http://www.w3.org/2001/10/synthesis">'
            f'<voice name="{AZURE_VOICE}">{escape(text)}</voice></speak>'
        )
        await self.hold(len(ssml.encode()) * self.price, emit)
        endpoint = (
            f"https://{self.region}.tts.speech.microsoft.com/cognitiveservices/v1"
        )
        headers = {
            "Ocp-Apim-Subscription-Key": self.speech_key,
            "Content-Type": "application/ssml+xml",
            "X-Microsoft-OutputFormat": "raw-48khz-16bit-mono-pcm",
            "User-Agent": "AuroraVoice12",
        }
        async with ClientSession(
            timeout=ClientTimeout(total=45, sock_read=15), trust_env=False
        ) as http:
            async with http.post(
                endpoint, headers=headers, data=ssml.encode(), allow_redirects=False
            ) as response:
                if response.status != 200 or response.content_type not in (
                    "audio/pcm",
                    "application/octet-stream",
                    "audio/x-pcm",
                    "audio/raw",
                ):
                    raise ServiceError()
                buf = bytearray()
                total = 0
                async for part in response.content.iter_chunked(9600):
                    total += len(part)
                    if total > 5760000:
                        raise ServiceError()
                    buf.extend(part)
                    while len(buf) >= 9600:
                        yield bytes(buf[:9600])
                        del buf[:9600]
                if not total or len(buf) % 2:
                    raise ServiceError()
                if buf:
                    yield bytes(buf)

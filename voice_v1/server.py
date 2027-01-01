"""Local WebSocket transport. Never accept access keys on HTTP paths."""

import argparse
import asyncio
import hmac
import json
import secrets
import sys
import time
import webbrowser
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from aiohttp import WSMsgType, web

from .local import MODELS, Baya, Decoder
from .routing import CUES, Lane
from .session import Session
from .speech import Mood, Profile


class Host:
    def __init__(self, root, threads, serena=None, warm=False, tiny=False):
        self.root = root
        self.chat = None
        self.tts = Baya(root, threads)
        self.voices = {"baya": self.tts}
        if tiny:
            from .tiny import Tiny

            self.voices["tiny"] = Tiny(root)
        if serena:
            from .serena import Serena

            self.voices["serena"] = Serena(root, threads, serena)
        self.lane = Lane()
        self.slow_lane = Lane()
        self.slowpool = ThreadPoolExecutor(1)
        self.cues = {}
        if warm:
            for cue in CUES:
                phrase = next(Mood().plan(cue, Profile(adaptive=False)))
                self.cues[cue] = self.tts.render(phrase)[0]
        self.providers = [
            name for name, folder in MODELS.items() if (root / folder).is_dir()
        ]
        self.ttspool = ThreadPoolExecutor(1)
        self.asrpool = ThreadPoolExecutor(1)
        self.decoder = None

        self.asr_lock = asyncio.Lock()

    @staticmethod
    async def serialized(lock, pool, func, *args):
        # A cancelled coroutine must not release a still-running native worker.
        # Waiters are cancellable before they reach the executor.
        await lock.acquire()
        try:
            job = asyncio.get_running_loop().run_in_executor(pool, func, *args)
        except BaseException:
            lock.release()
            raise

        def done(f):
            lock.release()
            if not f.cancelled():
                f.exception()

        job.add_done_callback(done)
        return await asyncio.shield(job)

    async def render(self, p):
        return await self.lane.run(self.ttspool, self.tts.render, p, "normal")

    async def render_request(self, p, request):
        if (
            request.provider == "baya"
            and request.priority == "high"
            and request.quality == "fast"
            and p.text in self.cues
        ):
            return self.cues[p.text], dict(
                mode="critical_cache", words=[], focus=[], actualPace=104
            )
        t = time.monotonic()

        def execute(phrase):
            start = time.monotonic()
            pcm, meta = self.voices[request.provider].render(phrase)
            return pcm, dict(
                meta,
                queueMs=round((start - t) * 1000, 2),
                computeMs=round((time.monotonic() - start) * 1000, 2),
            )

        if request.provider == "serena":
            return await self.slow_lane.run(self.slowpool, execute, p, request.priority)
        return await self.lane.run(self.ttspool, execute, p, request.priority)

    def recognize(self, name, pcm):
        if not self.decoder or self.decoder.name != name:
            self.decoder = (
                self.tts.align if name == "vosk" else Decoder(self.root, name)
            )
        return self.decoder.decode(pcm)

    async def decode(self, name, pcm):
        return await self.serialized(
            self.asr_lock, self.asrpool, self.recognize, name, pcm
        )

    def close(self):
        if self.chat:
            self.chat.close()
        for pool in (self.ttspool, self.asrpool, self.slowpool):
            pool.shutdown(cancel_futures=True)


def application(host, key, port):
    app = web.Application(client_max_size=32768)
    authority = f"127.0.0.1:{port}"
    sockets = set()

    async def socket(request):
        if request.host != authority or request.headers.get("Origin") not in (
            None,
            "http://" + authority,
        ):
            raise web.HTTPForbidden()
        if len(sockets) >= 4:
            raise web.HTTPTooManyRequests()
        ws = web.WebSocketResponse(max_msg_size=32768, heartbeat=15, compress=False)
        sockets.add(ws)
        s = Session(host, ws.send_json)
        try:
            await ws.prepare(request)
            msg = await ws.receive(timeout=4)
            if msg.type != WSMsgType.TEXT or not hmac.compare_digest(
                msg.data.encode(), key.encode()
            ):
                await ws.close(code=1008)
                return ws
            await s.dispatch(dict(op="capabilities"))
            last, tokens = time.monotonic(), 100.0
            async for msg in ws:
                now = time.monotonic()
                tokens = min(100, tokens + (now - last) * 60) - 1
                last = now
                if tokens < 0:
                    await ws.close(code=1008)
                    break
                try:
                    if msg.type == WSMsgType.BINARY:
                        if not s.listener:
                            continue
                        if not 1024 <= len(msg.data) <= 8192 or len(msg.data) % 2:
                            raise ValueError()
                        s.frames.put_nowait(msg.data)
                    elif msg.type == WSMsgType.TEXT:
                        await s.dispatch(json.loads(msg.data))
                    else:
                        break
                except asyncio.QueueFull:
                    await s.unlisten()
                except (
                    ValueError,
                    TypeError,
                    KeyError,
                    AttributeError,
                    RecursionError,
                    OverflowError,
                ):
                    await s.emit("error", code="invalid_or_busy")
        except (ConnectionError, asyncio.TimeoutError):
            pass
        finally:
            await s.close()
            sockets.discard(ws)
            if ws.prepared:
                await ws.close()
        return ws

    async def studio(request):
        if request.host != authority:
            raise web.HTTPForbidden()
        return web.FileResponse(
            Path(__file__).with_name("studio.html"),
            headers={
                "Content-Security-Policy": f"default-src 'none'; script-src 'unsafe-inline' blob:; style-src 'unsafe-inline'; connect-src ws://{authority}; frame-ancestors 'none'",
                "Cache-Control": "no-store",
                "Referrer-Policy": "no-referrer",
            },
        )

    async def shutdown(app):
        await asyncio.gather(*(ws.close(code=1001) for ws in list(sockets)))

    app.on_shutdown.append(shutdown)
    app.router.add_get("/", studio)
    app.router.add_get("/v1", socket)
    return app


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--models", type=Path, required=True)
    parser.add_argument("--port", default=48761, type=int)
    parser.add_argument("--threads", default=1, type=int)
    parser.add_argument(
        "--serena",
        choices=["float32", "bf16"],
        help="Load optional local CustomVoice alongside Baya",
    )
    parser.add_argument("--self-check", action="store_true")
    parser.add_argument("--tiny", action="store_true")
    parser.add_argument(
        "--local-chat", type=Path, help="trusted local llama-server path"
    )
    parser.add_argument("--warm-cues", action="store_true")
    parser.add_argument("--open", action="store_true")
    args = parser.parse_args()
    if not args.open and not sys.stdout.isatty():
        parser.error(
            "Use --open or an interactive terminal. Do not log the pairing link."
        )
    host = Host(args.models, args.threads, args.serena, args.warm_cues, args.tiny)
    if args.local_chat:
        from .chat_host import ChatHost

        host.chat = ChatHost(args.models, args.local_chat)
    key = secrets.token_urlsafe(32)
    app = application(host, key, args.port)
    url = f"http://127.0.0.1:{args.port}/#" + key

    async def serve():
        runner = web.AppRunner(app, access_log=None, shutdown_timeout=5)
        await runner.setup()
        try:
            await web.TCPSite(runner, "127.0.0.1", args.port).start()
            if args.self_check:
                from .self_check import run

                await asyncio.wait_for(run(url), 120)
                return
            if args.open:
                webbrowser.open(url)
            else:
                print("Private session link (keep local)", url, flush=True)
            await asyncio.Event().wait()
        finally:
            await runner.cleanup()

    try:
        asyncio.run(serve())
    except KeyboardInterrupt:
        pass
    finally:
        host.close()


if __name__ == "__main__":
    main()

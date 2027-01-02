"""Variable loopback soak. Real providers, simulated input and output, no cloud."""

import argparse, asyncio, json, os, secrets, sys, time, hashlib, shutil, subprocess
from pathlib import Path
import psutil
from aiohttp import web
from .server import Host, application
from .local import downsample
from .speech import Mood, Profile
from .sdk import connect
from .bridge import Bridge, receive

clock = time.perf_counter


def busy():
    until = clock() + 1.4
    while clock() < until:
        hashlib.sha256(bytes(262144)).digest()


def video():
    if not shutil.which("nvidia-smi"):
        return None
    try:
        return subprocess.check_output(
            ["nvidia-smi", "--query-gpu=memory.used", "--format=csv,noheader,nounits"],
            timeout=3,
            text=True,
        ).strip()
    except Exception:
        return None


async def run(root, seconds, binary=None):
    host = Host(root, 1, warm=True)
    if binary:
        from .chat_host import ChatHost

        host.chat = ChatHost(root, binary)
    port = 48784
    key = secrets.token_urlsafe(32)
    url = f"http://127.0.0.1:{port}/#{key}"
    runner = web.AppRunner(application(host, key, port), access_log=None)
    await runner.setup()
    proc = psutil.Process()
    proc.cpu_percent()
    start = clock()

    def report(event, **fields):
        print(
            json.dumps(dict(event=event, seconds=round(clock() - start, 3), **fields)),
            flush=True,
        )

    def sample():
        kids = proc.children(recursive=True)
        return dict(
            rss=proc.memory_info().rss,
            threads=proc.num_threads(),
            handles=proc.num_handles() if os.name == "nt" else proc.num_fds(),
            cpu=proc.cpu_percent(),
            children=len(kids),
            childRSS=sum(k.memory_info().rss for k in kids if k.is_running()),
            ttsWaiters=len(host.lane.waiters),
        )

    async def monitor():
        while True:
            report("resources", **sample(), gpuUsedMiB=await asyncio.to_thread(video))
            await asyncio.sleep(10)

    async def exercise(index, role):
        async with connect(url) as c:
            stream = receive(c.events())

            async def until(kind):
                async for e in stream:
                    if e["event"] == kind:
                        return e
                    if e["event"] == "stop" and kind != "stop":
                        raise RuntimeError(e["reason"])
                raise ConnectionError

            await until("capabilities")
            await c.command(
                "profile",
                settings={
                    "pace": (98, 104, 108)[index % 3],
                    "emotion": ("спокойное", "дружелюбное")[index % 2],
                },
            )
            if role == 1:
                await Bridge(c).game_mode(True)
                await until("route")
                await c.speak(
                    "Я нашла железо в соседней пещере. Пойдём посмотрим?", source="game"
                )
                phrase = await until("phrase")
                await until("pcm")
                if index % 3 == 0:
                    c.ws.get_extra_info("socket").shutdown(2)
                    report("linkLoss")
                    return
                await c.playhead(phrase, min(960, phrase["samples"]))
                await until("playhead")
                await c.speak("Осторожно!", "danger", source="game", ttlMs=3000)
                assert (await until("stop"))["reason"] == "priority"
                await c.played(await until("boundary"))
                await until("end")
            else:
                if binary:
                    await c.command("conversation", mode="local")
                    await until("conversation")
                await c.command(
                    "listen",
                    mode="auto",
                    provider="zip",
                    consent=True,
                    aec=True,
                    dialog=True,
                )
                await until("listening")
                await c.speak("Подожди, я нашла кое-что интересное.")
                await until("pcm")

                async def inject():
                    for i in range(0, len(clip), 2048):
                        await c.input_pcm(clip[i : i + 2048].ljust(2048, bytes(1)))
                        await asyncio.sleep(0.064)

                feeder = asyncio.create_task(inject())
                try:
                    assert (await until("stop"))["reason"] == "interrupt"
                    await until("final")
                    t = clock()
                    await until("pcm")
                    report("reply", afterFinalMs=(clock() - t) * 1000)
                finally:
                    feeder.cancel()
                    await asyncio.gather(feeder, return_exceptions=True)
                if index % 2:
                    await c.command("cancel")
                    await until("stop")
                else:
                    async for e in stream:
                        if e["event"] == "boundary":
                            await c.played(e)
                        if e["event"] == "end":
                            break
                        if e["event"] == "stop":
                            raise RuntimeError(e["reason"])
                await c.command("unlisten")
                await until("listening")
            await c.command("health")
            state = await until("health")
            report(
                "drained",
                role=role,
                **{
                    k: state[k]
                    for k in ("queued", "pending", "pendingSamples", "inputQueue")
                },
            )
            assert not any(
                state[k] for k in ("queued", "pending", "pendingSamples", "inputQueue")
            )

    count = failures = 0
    watcher = None
    try:
        await web.TCPSite(runner, "127.0.0.1", port).start()
        clip = downsample(
            (await host.render(next(Mood().plan("Привет!", Profile()))))[0]
        ) + bytes(32000)
        start = clock()
        report("start", target=seconds, localLLM=bool(binary))
        watcher = asyncio.create_task(monitor())
        while clock() - start < seconds:
            concurrent = [exercise(count, 0), exercise(count, 1)]
            if count % 4 == 1:
                concurrent.append(asyncio.to_thread(busy))
            try:
                async with asyncio.timeout(90):
                    results = await asyncio.gather(*concurrent, return_exceptions=True)
                    for r in results:
                        if isinstance(r, BaseException):
                            raise r
            except Exception as e:
                failures += 1
                report("failure", cycle=count, reason=type(e).__name__)
            count += 1
            pause = (10, 18, 8, 90, 3, 14)[(count - 1) % 6]
            await asyncio.sleep(min(pause, max(0, seconds - (clock() - start))))
        report("finish", cycles=count, failures=failures, **sample())
    finally:
        if watcher:
            watcher.cancel()
            await asyncio.gather(watcher, return_exceptions=True)
        await runner.cleanup()
        host.close()
        report("closed", **sample())
    if failures:
        raise SystemExit(1)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("models", type=Path)
    parser.add_argument("--seconds", type=int, default=28800)
    parser.add_argument("--local-chat", type=Path)
    a = parser.parse_args()
    asyncio.run(run(a.models, a.seconds, a.local_chat))

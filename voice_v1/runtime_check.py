"""Fresh runtime test, never touches the microphone, speakers or API keys."""

import asyncio
import secrets
import sys
from pathlib import Path

from aiohttp import web

from .game_client import run, scenarios
from .nexora_client import run as island
from .listen import Gate
from .local import downsample
from .server import Host, application
from .speech import Mood, Profile


async def main(root):
    host = Host(root, 1, warm=True)
    port = 48765
    key = secrets.token_urlsafe(32)
    url = f"http://127.0.0.1:{port}/#{key}"
    runner = web.AppRunner(application(host, key, port), access_log=None)
    await runner.setup()
    try:
        await web.TCPSite(runner, "127.0.0.1", port).start()
        print("dual samples", await asyncio.gather(run(url), run(url)))
        print("reconnected", await run(url))
        p = next(Mood().plan("Аврора, привет!", Profile()))
        pcm = downsample((await host.render(p))[0])
        assert any(k == "final" for k, _ in Gate().feed(pcm + bytes(32000)))
        print("game", await scenarios(url))
        print("bridge", await island(url, pcm))
        for engine in ("giga", "zip", "vosk"):
            text = await host.decode(engine, pcm)
            print(engine, text)
            assert text
    finally:
        await runner.cleanup()
        host.close()


if __name__ == "__main__":
    asyncio.run(asyncio.wait_for(main(Path(sys.argv[1])), 240))

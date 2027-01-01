"""Model, socket and headless browser checks on local hardware. No real devices."""

import asyncio
import secrets
import shutil
import sys
import time
import wave
from pathlib import Path

import numpy as np
from aiohttp import web
from playwright.async_api import async_playwright

from .game_client import run
from .listen import wake
from .local import downsample
from .sdk import connect
from .server import Host, application
from .speech import Mood, Profile


async def main(root):
    entered, release = asyncio.Event(), asyncio.Event()

    class Observed(Host):
        async def render_request(self, phrase, request):
            if phrase.text.startswith("Как у тебя") and not release.is_set():
                entered.set()
                await asyncio.wait_for(release.wait(), 20)
            return await super().render_request(phrase, request)

    host = Observed(root, 1)
    port = 48763
    key = secrets.token_urlsafe(32)
    url = f"http://127.0.0.1:{port}/#{key}"
    runner = web.AppRunner(application(host, key, port), access_log=None)
    await runner.setup()
    await web.TCPSite(runner, "127.0.0.1", port).start()
    try:
        print("game dual sink", await asyncio.gather(run(url), run(url)), flush=True)
        async with async_playwright() as pw:
            browser = await pw.chromium.launch(
                executable_path=shutil.which("chromium"),
                args=[
                    "--no-sandbox",
                    "--use-fake-device-for-media-stream",
                    "--use-fake-ui-for-media-stream",
                ],
            )
            page = await browser.new_page(viewport=dict(width=1480, height=980))
            errors = []

            async def wait(expr):
                async with asyncio.timeout(30):
                    while not await page.evaluate(expr):
                        await asyncio.sleep(0.07)

            page.on(
                "pageerror",
                lambda e: (print(str(e), flush=True), errors.append(str(e))),
            )
            await page.goto(url)
            await wait("document.getElementById('state').textContent=='Готово'")
            await page.evaluate(
                "window.framesQA=[];addEventListener('aurora-voice-frame',e=>framesQA.push(e.detail))"
            )
            await page.click("#speak")
            await wait("document.getElementById('state').textContent=='Озвучивание'")
            await asyncio.wait_for(entered.wait(), 15)
            await wait("framesQA.some(f=>f.state==='playing' && f.jaw>0)")
            print(
                "PASS first WebAudio output clock + nonzero frame before second synthesis"
            )
            release.set()
            await page.click("#pause")
            await wait("document.getElementById('pause').textContent=='Продолжить'")
            await page.click("#pause")
            await wait("!document.getElementById('save').disabled")
            async with page.expect_download() as downloaded:
                await page.click("#save")
            with wave.open(str(await (await downloaded.value).path())) as w:
                assert w.getframerate() == 48000 and w.getnframes() > 48000
                print("browser export samples", w.getnframes())
            await page.fill(
                "#line",
                "Сегодня в Discord встреча в 14:30. Теперь проверим ещё одну фразу.",
            )
            await page.click("#speak")
            await wait("document.getElementById('state').textContent=='Озвучивание'")
            await page.screenshot(path="studio11.png", full_page=True)
            await page.click("#stop")
            await wait(
                "document.getElementById('state').textContent.includes('Остановлено')"
            )
            assert await page.evaluate("sources.size===0")
            assert await page.evaluate(
                "framesQA.some(f=>f.jaw>0) && framesQA.at(-1).state==='stop' && framesQA.at(-1).jaw===0"
            )
            print("PASS PCM visual activity and stop")
            await page.click("#listen")
            await wait("armed && recording")
            await page.click("#off")
            assert await page.evaluate("!stream && !recording")
            await page.set_viewport_size(dict(width=390, height=844))
            print(
                "mobile width",
                await page.evaluate("document.documentElement.scrollWidth"),
            )
            print("errors", errors, flush=True)
            assert not errors
            await browser.close()
        phrase = next(Mood().plan("Аврора, привет! Как у тебя дела?", Profile()))
        pcm = downsample((await host.render(phrase))[0])
        for name in host.providers:
            text = await host.decode(name, pcm)
            print("wake standalone", name, text, bool(wake(text)), flush=True)
        async with connect(url) as c:
            stream = c.events()

            async def until(kind):
                async for e in stream:
                    if e["event"] == "error":
                        raise RuntimeError(e["code"])
                    if e["event"] == kind:
                        return e
                raise RuntimeError("closed")

            await until("capabilities")
            await c.command(
                "listen",
                mode="auto",
                provider="giga",
                dialog=True,
                consent=True,
                aec=True,
            )
            await until("listening")
            await c.speak("Это фраза, которую нужно перебить.")
            await until("boundary")
            for i in range(0, len(pcm) + 20000, 2048):
                await c.input_pcm(pcm[i : i + 2048].ljust(2048, b"\0"))
            stop = await until("stop")
            assert stop["reason"] == "interrupt"
            recognized = (await until("final"))["text"]
            print("VAD auto interruption, heard:", recognized, flush=True)
            assert recognized
            await until("pcm")
            await c.command("unlisten")
            await c.command("cancel")
            await until("stop")
            latency = []
            for _ in range(40):
                await c.speak("Микрофон выключен.")
                await until("pcm")
                t = time.monotonic()
                await c.command("cancel")
                await until("stop")
                latency.append((time.monotonic() - t) * 1000)
            print(
                "40 controls after PCM, client cancel to stop event ms p50/95/99",
                np.percentile(latency, [50, 95, 99]),
                flush=True,
            )
    finally:
        await runner.cleanup()
        host.close()


if __name__ == "__main__":
    asyncio.run(asyncio.wait_for(main(Path(sys.argv[1])), 180))

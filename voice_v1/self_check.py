"""Portable acceptance without browser prompts, capture, or cloud requests."""

from aiohttp import ClientSession
from .sdk import connect


async def run(url):
    async with ClientSession(trust_env=False) as http:
        async with http.get(url.split("#")[0]) as r:
            assert r.status == 200 and 'id="dialogue"' in await r.text()
    async with connect(url) as c:
        events = c.events()

        async def until(name):
            async for e in events:
                if e["event"] in ("error", "stop"):
                    raise RuntimeError(e.get("reason") or e.get("code"))
                if e["event"] == "boundary":
                    await c.played(e)
                if e["event"] == name:
                    return e
            raise ConnectionError()

        caps = await until("capabilities")
        assert caps["localChat"] and "tiny" in caps["voices"]
        await c.route("fast", "tiny", True)
        await until("route")
        await c.speak("Илья, привет!")
        assert len((await until("pcm"))["data"]) > 0
        await until("end")
        await c.route("fast", "baya", True)
        await until("route")
        await c.command("conversation", mode="local")
        await until("conversation")
        await c.command("ask", text="Привет, как твои дела?")
        await until("firstToken")
        await until("pcm")
        await until("end")
        print("PASS Studio HTTP, Tiny ONNX, local GGUF chat to Baya, PCM and ACK")

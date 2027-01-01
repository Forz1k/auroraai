"""Manual SDK integration test. Receives a synthetic command, never opens a device."""

import asyncio, getpass
from .bridge import Bridge, receive
from .sdk import connect


async def run(link, fixture=None):
    async with connect(link) as client:
        b = Bridge(client)
        events = receive(client.events(), b)

        async def until(kind):
            async for e in events:
                if e["event"] == kind:
                    return e
            raise ConnectionError()

        await until("capabilities")
        await b.game_mode(True)
        assert (await until("route"))["quality"] == "fast"
        await b.notification("Проверка завершена.")
        e = await until("phrase")
        assert b.caption and e["source"] == "island"
        buf = bytearray()
        async for part in events:
            if part["event"] == "pcm":
                buf.extend(part["data"])
            if part["event"] == "boundary":
                break
        await b.control("pause")
        await until("pause")
        assert b.paused
        await b.control("resume")
        await until("resume")
        m = b.mirror(e["id"], bytes(buf))
        assert m.frame(len(buf) // 2, 6)["jaw"] == 0
        await client.played(part)
        await until("end")
        assert not b.caption
        await b.game_mode(False)
        assert (await until("route"))["quality"] == "balanced"
        if fixture is not None:
            await b.set_listening(True, consent=True)
            await until("listening")
            assert b.listening
            for i in range(0, len(fixture) + 20000, 2048):
                await client.input_pcm(fixture[i : i + 2048].ljust(2048, b"\0"))
                await asyncio.sleep(0.035)
            text = (await until("final"))["text"]
            assert "привет" in text.lower()
            await b.set_listening(False)
            await until("listening")
            assert not b.listening
            await client.speak("Привет!", source="island", group="dialog")
            await until("boundary")
            await b.control("cancel")
            await until("stop")
        return "PASS notifications, captions, controls, visual adapter, quality" + (
            ", synthetic voice input" if fixture is not None else ""
        )


if __name__ == "__main__":
    print(asyncio.run(asyncio.wait_for(run(getpass.getpass("Session link: ")), 60)))

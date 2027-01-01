"""Test sink only. Consumes audio without a device and acknowledges receipt."""

import asyncio
import getpass

from .sdk import connect


async def run(link):
    async with connect(link) as client:
        samples = 0
        async for event in client.events():
            kind = event["event"]
            if kind == "capabilities":
                await client.command(
                    "emotion", settings=dict(emotion="обеспокоенное", intensity=0.8)
                )
                await client.speak("Осторожно! Отойди от стены.", "danger", ttlMs=60000)
            elif kind == "pcm":
                samples += len(event["data"]) // 2
            elif kind == "boundary":
                await client.played(event)
            elif kind == "end":
                assert event["played"] == samples > 0
                await client.speak("Теперь можно вернуться.", "success")
                await client.command("cancel")
            elif kind == "stop":
                if event["reason"] != "cancel" or not samples:
                    raise RuntimeError("unexpected stop")
                return samples
            elif kind == "error":
                raise RuntimeError(event["code"])
        raise ConnectionError("disconnected")


async def scenarios(link):
    from .bridge import stereo, receive

    async with connect(link) as client:
        events = receive(client.events())

        async def until(kind):
            async for e in events:
                if e["event"] == kind:
                    return e
            raise ConnectionError()

        assert (await until("capabilities"))["criticalCache"]
        await client.route("fast")
        await until("route")

        async def say(text, scene, group, **opts):
            await client.speak(
                text, scene, source="game", gameSession="world-7", group=group, **opts
            )

        await say(
            "Сейчас я покажу тебе, где нашла железо. Рядом с пещерой я оставила факелы. Давай подождём здесь.",
            "chat",
            "story",
        )
        await until("pcm")
        await say("Я нашла железо.", "resource", "loot", priority="low")
        await say("Нам нанесли урон.", "damage", "hit", emotion="обеспокоенное")
        await say("Осторожно!", "danger", "mob", ttlMs=4000)
        assert (await until("stop"))["reason"] == "priority"
        event = await until("phrase")
        assert event["group"] == "mob" and event["mode"] == "critical_cache"
        await say("Задание выполнено.", "success", "task", emotion="радостное")
        await say("Старое событие.", "chat", "obsolete", ttlMs=5)
        await say("Удалённое событие.", "chat", "discard")
        await client.cancel_group("world-7", "discard")
        await asyncio.sleep(0.02)
        order = []
        expired = []
        async for e in events:
            if e["event"] == "pcm":
                assert len(stereo(e["data"], (3.0, 1.0, -2.0))) == len(e["data"]) * 2
            if e["event"] == "boundary":
                await client.played(e)
            if e["event"] == "dropped":
                expired.append(e["group"])
            if e["event"] == "end":
                order.append(e["group"])
                if len(order) == 4:
                    break
        assert order == ["mob", "hit", "task", "loot"] and expired == ["obsolete"], (
            order,
            expired,
        )
        await say("До встречи в игре.", "chat", "exit")
        await until("pcm")
        # Deliberately break transport without close or playback ACK.
        client.ws._response.connection.transport.abort()
    async with connect(link) as client:
        await client.command("state")
        async for e in receive(client.events()):
            if e["event"] == "state":
                assert not e["active"] and not e["pending"] and not e["listening"]
                return order, expired
        raise ConnectionError()


if __name__ == "__main__":
    print(
        asyncio.run(asyncio.wait_for(scenarios(getpass.getpass("Session link: ")), 120))
    )

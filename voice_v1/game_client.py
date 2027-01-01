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
                await client.speak("Осторожно! Отойди от стены.", "danger")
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


if __name__ == "__main__":
    print(
        "Consumed samples",
        asyncio.run(asyncio.wait_for(run(getpass.getpass("Session link: ")), 60)),
    )

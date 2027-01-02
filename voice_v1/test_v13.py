import asyncio, unittest, tempfile, json
from pathlib import Path
from unittest.mock import AsyncMock, patch
from .test_engine import Stub
from .session import Session
from .desktop import valid, inventory, checked


class Qualification(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.log = []

        async def send(e):
            self.log.append(e)

        self.s = Session(Stub(), send)

    async def asyncTearDown(self):
        await self.s.close()

    async def test_conversation_profile_switch(self):
        settings = dict(pace=105)
        command = dict(op="route", quality="natural", provider="baya", settings=settings)
        before = self.s.profile
        with self.assertRaises(ValueError):
            await self.s.dispatch(command)
        command["settings"] = dict(
            pace=105, gap=80, emotion="дружелюбное", adaptive=True,
            intensity=.85, focus=.78, contour=.32,
        )
        await self.s.dispatch(command)
        self.assertEqual(self.log[-1]["code"], "alignment_unavailable")
        self.assertEqual((self.s.quality, self.s.profile), ("balanced", before))
        self.s.host.align = object()
        await self.s.dispatch(command)
        self.assertEqual(self.log[-1]["settings"], command["settings"])
        self.assertEqual((self.s.quality, self.s.profile.focus), ("natural", .78))
        self.assertIsNone(self.s.listener)
        self.assertFalse(self.s.q)

    async def test_resume_after_silence(self):
        self.s.host.decode = AsyncMock(return_value="вся фраза")
        for tail in (b"a", b"b"):
            self.s.spec = (b"a", asyncio.create_task(asyncio.sleep(0, result="начало")))
            text, hit = await self.s.recognize_final("zip", tail)
            self.assertEqual(hit, tail == b"a")
            self.assertEqual(text, "начало" if hit else "вся фраза")
        self.s.host.decode.assert_awaited_once_with("zip", b"b")

    async def test_played_cursor(self):
        s = self.s
        s.pending[7] = (1000, "Не закончили.")

        async def send(n):
            await s.dispatch(dict(op="playhead", generation=0, id=7, samples=n))

        await send(350)
        for n in (1, True, 1001, -1):
            with self.assertRaises(ValueError):
                await send(n)
        await s.cancel("interrupt")
        self.assertEqual(self.log[-1]["partialSamples"], 350)
        self.assertFalse(s.conversation.history)
        await send(800)
        self.assertEqual(s.head, 0)

    async def test_main_provider(self):
        class Provider:
            heard = []

            async def stream(self, question):
                yield "Привет!"

            async def aclose(self):
                pass

        p = Provider()
        p.heard = p.heard.append
        s = self.s
        s.conversation.engine = p
        await s.dispatch(dict(op="conversation", mode="aurora"))
        await s.dispatch(dict(op="ask", text="Кто здесь?"))
        async with asyncio.timeout(5):
            while not any(e["event"] == "boundary" for e in self.log):
                await asyncio.sleep(0.01)
        await s.dispatch(dict(op="played", id=1, generation=0))
        self.assertEqual(Provider.heard, ["Привет!"])
        self.assertFalse(s.conversation.history)

    def test_corrupt(self):
        with tempfile.TemporaryDirectory() as name:
            p = Path(name)
            f = p / "test"
            f.write_bytes(b"ok")
            d = inventory(p)
            (p / "integrity.json").write_text(json.dumps(d))
            self.assertTrue(valid(p))
            with patch("voice_v1.desktop.urlopen", side_effect=OSError):
                checked("unused", f, d["test"], 2)
                f.write_bytes(b"bad")
                self.assertFalse(valid(p))
                with self.assertRaises(OSError):
                    checked("unused", f, d["test"], 2)
                self.assertEqual(f.read_bytes(), b"bad")

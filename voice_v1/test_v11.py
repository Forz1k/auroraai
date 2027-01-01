import asyncio
import unittest
from concurrent.futures import ThreadPoolExecutor
from types import SimpleNamespace
from .test_engine import Stub
from .session import Session
from .routing import Lane
from .bridge import Bridge, stereo
from .speech import Profile, Mood, conversational


class Routing(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.events = []

        async def send(e):
            self.events.append(e)

        host = Stub()
        host.voices = dict(
            baya=host, serena=SimpleNamespace(identity="other", sha="other", align=None)
        )
        self.s = Session(host, send)

    async def asyncTearDown(self):
        await self.s.close()

    async def test_switch(self):
        op = dict(op="route", quality="natural", provider="serena")
        await self.s.dispatch(op)
        self.assertEqual(self.events[-1]["code"], "identity_confirmation_required")
        self.assertEqual(self.s.provider, "baya")
        await self.s.dispatch(dict(op, confirmVoice=True))
        await self.s.dispatch(dict(op="capabilities"))
        event = self.events[-1]
        self.assertEqual(event["voice"], "other")
        self.assertFalse(event["voices"]["serena"]["styleInstructions"])
        await self.s.dispatch(dict(op="route", quality="live"))
        self.assertEqual(self.events[-1]["code"], "route_unavailable")
        self.assertEqual(self.s.provider, "serena")

    async def test_expired(self):
        self.s.ready.clear()
        await self.s.enqueue("Стоп!", ttlMs=5)
        async with asyncio.timeout(2):
            while self.s.active:
                await asyncio.sleep(0.01)
        self.assertEqual(self.events[-1]["reason"], "expired")
        self.assertFalse(any(e["event"] == "pcm" for e in self.events))
        for bad in (True, 0, 120001, "1", float("nan")):
            with self.assertRaises(ValueError):
                await self.s.enqueue("Тест.", ttlMs=bad)

    async def test_expiry_preserves_next(self):
        self.s.ready.clear()
        await self.s.enqueue("Предупреждение.", ttlMs=5, group="old")
        await self.s.enqueue("Проверка.", group="new")
        async with asyncio.timeout(3):
            while not any(e["event"] == "dropped" for e in self.events):
                await asyncio.sleep(0.005)
            self.s.ready.set()
            while not any(e["event"] == "boundary" for e in self.events):
                await asyncio.sleep(0.005)
        self.assertEqual(
            [e["group"] for e in self.events if e["event"] == "phrase"], ["new"]
        )
        self.assertFalse(any(e["event"] == "stop" for e in self.events))

    async def test_capacity(self):
        self.s.ready.clear()
        for i in range(8):
            await self.s.enqueue("Фон.", priority="low", gameSession=str(i))
        await self.s.enqueue("Опасность!", priority="high")
        self.assertEqual(self.events[0]["reason"], "capacity")
        await self.s.cancel_group("1", "default")
        self.assertFalse(any(x.game == "1" for x in self.s.q))
        self.assertTrue(any(x.game == "2" for x in self.s.q))

    async def test_admission(self):
        lane = Lane()
        lane.busy = True
        result = []
        with ThreadPoolExecutor(1) as pool:
            jobs = [
                asyncio.create_task(lane.run(pool, result.append, i, p))
                for i, p in enumerate(["low", "normal", "high", "high"])
            ]
            await asyncio.sleep(0.001)
            jobs[2].cancel()
            await asyncio.gather(jobs[2], return_exceptions=True)
            lane.advance()
            await asyncio.gather(jobs[0], jobs[1], jobs[3])
        self.assertEqual(result, [3, 1, 0])
        self.assertFalse(lane.waiters)

    async def test_bridge(self):
        b = Bridge(None)
        with self.assertRaises(PermissionError):
            await b.set_listening(True)
        b.accept(dict(event="stop", generation=2))
        b.accept(dict(event="phrase", generation=1, plan={"text": "старое"}, id=1))
        self.assertFalse(b.caption)
        self.assertEqual(stereo(b"\x11\x00", (1, 0, 0)), bytes(2) + b"\x11\x00")

    def test_context(self):
        a, b = list(conversational(Mood(), "Осторожно! Получилось!", Profile()))
        self.assertLess(a.pace, b.pace)


class Limits(unittest.IsolatedAsyncioTestCase):
    async def test_isolation_and_size(self):
        from aiohttp import WSServerHandshakeError
        from aiohttp.test_utils import TestClient, TestServer
        from .server import application

        async with TestClient(TestServer(application(Stub(), "pair", 48761))) as client:

            async def begin():
                ws = await client.ws_connect("/v1", headers={"Host": "127.0.0.1:48761"})
                await ws.send_str("pair")
                await ws.receive_json()
                return ws

            sessions = [await begin() for _ in range(4)]
            with self.assertRaises(WSServerHandshakeError) as err:
                await begin()
            self.assertEqual(err.exception.status, 429)
            await sessions[0].send_json(dict(op="speak", text="Индивидуально."))
            await sessions[1].send_json(dict(op="state"))
            self.assertFalse((await sessions[1].receive_json())["active"])
            await sessions[2].send_str("x" * 33000)
            self.assertEqual((await sessions[2].receive(timeout=5)).data, 1009)
            for s in sessions:
                await s.close()

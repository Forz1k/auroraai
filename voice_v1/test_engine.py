import asyncio
import hashlib
import unittest

import numpy as np
from aiohttp import WSServerHandshakeError
from aiohttp.test_utils import TestClient, TestServer

from .corpus import PROMPTS
from .listen import wake
from .mirror import Mirror
from .sdk import Client, Dialog
from .server import application
from .session import Session
from .speech import STATES, Mood, Profile, normalize


class Text(unittest.TestCase):
    def test_numeric(self):
        s = normalize("16.05.2027 в 14:30, 21%, 42 ₽, 32 ГБ, 3,1 ГГц, ул. Мира, д. 2")
        for term in (
            "шестнадцатое мая",
            "седьмого года",
            "четырнадцать тридцать",
            "двадцать один процент",
            "сорок два рубля",
            "тридцать два гигабайта",
            "три целых одна десятая гигагерца",
            "улица Мира",
            "дом два",
        ):
            self.assertIn(term, s)

    def test_corpus(self):
        for _, short, long in PROMPTS:
            for t in (short, long):
                self.assertTrue(list(Mood().plan(normalize(t), Profile())))

    def test_names(self):
        self.assertEqual(
            normalize("**Aurora**, [Minecraft](https://site), Steam и Discord"),
            "Аврора, Майнкрафт, Стим и Дискорд",
        )
        self.assertEqual(
            normalize("TeachApp и NEXORA", {"NEXORA": "Нексора"}), "Тич Эп и Нексора"
        )
        self.assertEqual(normalize("Алла", {"Алла": "Аля"}), "Аля")

    def test_invalid(self):
        for t in (
            "",
            "\0",
            [],
            "/run",
            "tool: hello",
            "<cmd>",
            "[[debug]]",
            "01.13.2000",
            "я" * 5000,
        ):
            with self.assertRaises(ValueError):
                normalize(t)

    def test_long(self):
        self.assertGreater(
            len(list(Mood().plan(normalize("слово " * 600), Profile()))), 5
        )

    def test_history(self):
        mood = Mood()
        for state in list(STATES) * 10:
            old = mood.a
            p = next(mood.plan("Ты здесь?", Profile(emotion=state)))
            self.assertLessEqual(abs(old - p.activation), 1)
            self.assertTrue(85 <= p.pace <= 115)
        with self.assertRaises(ValueError):
            Profile(intensity=float("nan"))

    def test_wake(self):
        for t in ("Аврора!", "эй аврора привет", "Привет, Аврора"):
            self.assertTrue(wake(t))
        for t in ("авроры", "это аврора", "аврорабореалис"):
            self.assertFalse(wake(t))

    def test_mirror(self):
        pcm = np.full(48000, 2000, "<i2").tobytes()
        alignment = {
            "pcm_sha256": hashlib.sha256(pcm).hexdigest(),
            "phones": [(0, 0.2, "a"), (0.2, 0.6, "u"), (0.6, 1, "sil")],
        }
        m = Mirror(pcm, 1, alignment, {"a": "A", "u": "U"})
        self.assertEqual(len(m.frame(9500)["weights"]), 2)
        self.assertEqual(m.frame(35000)["jaw"], 0)
        self.assertEqual(m.frame(35000, 7)["jaw"], 0)
        with self.assertRaises(ValueError):
            m.frame(45000)
        with self.assertRaises(ValueError):
            Mirror(pcm + b"00", 1, alignment)
        self.assertEqual(Mirror(pcm, 1).frame(10000)["weights"], {})


class Stub:
    align = None
    identity = "test"
    sha = "none"
    providers = []

    def __init__(self):
        self.tts = self

    async def render(self, p):
        await asyncio.sleep(0.001)
        return bytes(12000), {}


class Lifecycle(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.log = []

        async def send(e):
            self.log.append(e)

        self.s = Session(Stub(), send)

    async def asyncTearDown(self):
        await self.s.close()

    async def wait(self, kind):
        async with asyncio.timeout(2):
            while not any(e["event"] == kind for e in self.log):
                await asyncio.sleep(0.002)

    async def test_cancel_race(self):
        for i in range(100):
            await self.s.enqueue("Тест.")
            if i % 2:
                await asyncio.sleep(0.001)
            await self.s.cancel()
        n = len(self.log)
        await asyncio.sleep(0.01)
        self.assertEqual(n, len(self.log))
        self.assertFalse(self.s.active)

    async def test_ack(self):
        await self.s.enqueue("Один. Два.")
        await self.wait("boundary")
        await self.s.dispatch(dict(op="played", generation=0, id=1))
        await self.s.cancel("interrupt")
        self.assertEqual(self.log[-1]["played"], 6000)
        await self.s.dispatch(dict(op="played", generation=0, id=2))
        self.assertFalse(self.s.pending)

    async def test_pause_queue(self):
        await self.s.enqueue("Один.")
        await self.s.dispatch(dict(op="pause"))
        await asyncio.sleep(0.02)
        self.assertFalse(self.s.pending)
        for i in range(8):
            await self.s.enqueue("Ещё.")
        with self.assertRaises(ValueError):
            await self.s.enqueue("Лишняя.")
        await self.s.dispatch(dict(op="resume"))
        await self.wait("pcm")

    async def test_private(self):
        with self.assertRaises(ValueError):
            await self.s.dispatch(
                dict(op="listen", mode="wake", provider="vosk", consent=False)
            )
        with self.assertRaises(ValueError):
            await self.s.dispatch(dict(op="profile", settings={"focus": 1}))

    async def test_provider_failure(self):
        async def fail(p):
            raise RuntimeError()

        self.s.host.render = fail
        await self.s.enqueue("Фраза.")
        await self.wait("stop")
        self.assertEqual(self.log[-1]["reason"], "RuntimeError")

    async def test_cloud_disabled_and_disconnect(self):
        async def fail(t, m):
            yield "Начало. "
            raise OSError()

        class Sink:
            async def send_json(_, msg):
                await self.s.dispatch(msg)

        c = Client(Sink())
        dialog = Dialog(c, provider=fail, turns=1)
        self.assertEqual(await dialog.answer("Вопрос", "balanced"), "unavailable")
        dialog.consent = True
        self.assertEqual(await dialog.answer("Вопрос", "live", True), "offline")
        self.assertEqual(dialog.turns, 0)
        await self.wait("pcm")

    async def test_stream(self):
        messages = []

        class Sink:
            async def send_json(_, m):
                messages.append(m["text"])

        async def source():
            yield "Од"
            yield "ин. Д"
            self.assertEqual(messages, ["Один."])
            yield "ва!"

        await Client(Sink()).speak_stream(source())
        self.assertEqual(messages, ["Один.", "Два!"])

    async def test_socket_auth(self):
        async with TestClient(
            TestServer(application(Stub(), "right", 48761))
        ) as client:
            headers = {"Host": "127.0.0.1:48761"}
            with self.assertRaises(WSServerHandshakeError):
                await client.ws_connect(
                    "/v1", headers=headers, origin="https://invalid.invalid"
                )
            ws = await client.ws_connect("/v1", headers=headers)
            await ws.send_str("wrong")
            self.assertEqual((await ws.receive()).data, 1008)
            ws = await client.ws_connect("/v1", headers=headers)
            await ws.send_str("right")
            self.assertEqual((await ws.receive_json())["event"], "capabilities")
            await ws.send_str("bad")
            self.assertEqual((await ws.receive_json())["event"], "error")
            await ws.send_json(dict(op="speak", text="Проверка."))
            await ws.receive_json()
            await ws.close()


class Concurrency(unittest.IsolatedAsyncioTestCase):
    async def test_cancel_during_inference_then_resume(self):
        import threading
        from concurrent.futures import ThreadPoolExecutor

        from .server import Host

        started = threading.Event()
        release = threading.Event()
        submitted = []

        def block(i):
            started.set()
            submitted.append(i)
            release.wait(2)

        with ThreadPoolExecutor(1) as pool:
            lock = asyncio.Lock()

            def start(i):
                return asyncio.create_task(Host.serialized(lock, pool, block, i))

            first = start(0)
            await asyncio.to_thread(started.wait, 1)
            first.cancel()
            await asyncio.gather(first, return_exceptions=True)
            self.assertTrue(lock.locked())
            waiters = [start(i) for i in range(1, 51)]
            await asyncio.sleep(0.005)
            for task in waiters[:-1]:
                task.cancel()
            release.set()
            await asyncio.gather(*waiters, return_exceptions=True)
            self.assertEqual(submitted, [0, 50])

    async def test_interrupt_stops_stream(self):
        results = []

        class Sink:
            async def send_json(_, msg):
                results.append(msg["op"])

        c = Client(Sink())

        async def chunks():
            yield "Первая. "
            await c.command("cancel")
            yield "Вторая. "

        await c.speak_stream(chunks())
        self.assertEqual(results, ["speak", "cancel"])

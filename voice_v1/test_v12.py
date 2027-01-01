import asyncio, hashlib, unittest
from types import SimpleNamespace
from unittest.mock import patch
import numpy as np
from .conversation import Conversation, ServiceError
from .session import Session
from .test_engine import Stub
from .bridge import Bridge
from .echo import Reference
from .gaming import Gaming


class Contracts(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.log = []

        async def send(e):
            self.log.append(e)

        host = Stub()
        host.chat = SimpleNamespace(endpoint=lambda: ("http://127.0.0.1:1", "unused"))
        self.s = Session(host, send)

    async def asyncTearDown(self):
        await self.s.close()

    async def wait(self, kind):
        async with asyncio.timeout(3):
            while not any(e["event"] == kind for e in self.log):
                await asyncio.sleep(0.002)

    async def test_cancel_stream_and_continue(self):
        done = asyncio.Event()

        async def source(*args):
            try:
                yield "Один. Два. "
                await asyncio.sleep(30)
            finally:
                done.set()

        await self.s.dispatch(dict(op="conversation", mode="local"))
        with patch("voice_v1.conversation.completion", source):
            await self.s.dispatch(dict(op="ask", text="Считай."))
            await self.wait("boundary")
            await self.s.dispatch(dict(op="played", generation=0, id=1))
            self.assertFalse(any(e["event"] == "textComplete" for e in self.log))
            await self.s.cancel("interrupt")
            self.assertTrue(done.is_set())
        self.assertEqual(
            [m["content"] for m in self.s.conversation.history], ["Считай.", "Один."]
        )
        inputs = []

        async def more(url, key, payload):
            inputs.extend(payload["messages"])
            yield "Продолжаю."

        with patch("voice_v1.conversation.completion", more):
            await self.s.dispatch(dict(op="ask", text="Дальше."))
            await self.wait("textComplete")
        self.assertEqual(inputs[-2]["content"], "Один.")
        await self.s.dispatch(dict(op="forget"))
        self.assertFalse(self.s.conversation.history)

    async def test_early_clause(self):
        async def text(*args):
            yield "Илья, я подготовила материалы для дома:"
            yield " "
            await asyncio.sleep(30)

        await self.s.dispatch(dict(op="conversation", mode="local"))
        with patch("voice_v1.conversation.completion", text):
            await self.s.dispatch(dict(op="ask", text="Как дела?"))
            await self.wait("boundary")
            self.assertFalse(any(e["event"] == "textComplete" for e in self.log))
            await self.s.dispatch(dict(op="played", generation=0, id=1))
            self.s.conversation.heard("Вторая фраза.")
            self.assertEqual(len(self.s.conversation.history), 2)
            self.assertIn(
                "материалы для дома", self.s.conversation.history[-1]["content"]
            )
            await self.s.cancel("interrupt")

    async def test_safe_cloud(self):
        c = self.s.conversation
        m = dict(mode="balanced", key="test-value-not-a-key", limitMicros=1)
        with self.assertRaises(ValueError):
            c.setup(m, None)
        c.setup(dict(m, consentText=True), None)
        with self.assertRaises(ServiceError):
            await anext(c.response("Один.", None, self.s.emit))
        self.assertEqual(c.used, 0)
        self.assertNotIn(m["key"], str(self.log))
        with self.assertRaises(ValueError):
            c.setup(dict(m, mode="premium", consentText=True), None)
        with self.assertRaises(ValueError):
            c.setup(
                dict(
                    m,
                    mode="premium",
                    consentText=True,
                    confirmVoice=True,
                    region="eastus.other",
                ),
                None,
            )

    async def test_transport_failure_then_offline(self):
        async def disconnected(*args):
            raise OSError()
            yield ""

        self.s.conversation.setup(
            dict(
                mode="balanced",
                key="test-value-not-a-key",
                limitMicros=5000,
                consentText=True,
            ),
            None,
        )
        with patch("voice_v1.conversation.completion", disconnected):
            await self.s.dispatch(dict(op="ask", text="Привет."))
            await self.wait("stop")
        self.assertGreater(self.s.conversation.used, 0)
        self.assertFalse(any(e["event"] == "pcm" for e in self.log))
        await self.s.dispatch(dict(op="conversation", mode="rules"))
        self.assertIsNone(self.s.conversation.key)
        await self.s.dispatch(dict(op="ask", text="Привет."))
        await self.wait("pcm")

    async def test_incremental_pcm_contract(self):
        event = asyncio.Event()

        async def text(*args):
            yield "Речь."

        async def pcm(*args):
            yield bytes(9600)
            yield bytes(9600)
            await event.wait()
            yield bytes(40)

        await self.s.dispatch(
            dict(
                op="conversation",
                mode="premium",
                consentText=True,
                confirmVoice=True,
                region="eastus",
                key="test-value-not-a-key",
                speechKey="test-value-not-a-key",
                azurePerMillion=20,
                limitMicros=5000,
            )
        )
        with (
            patch("voice_v1.conversation.completion", text),
            patch.object(Conversation, "azure", pcm),
        ):
            await self.s.dispatch(dict(op="ask", text="Тест."))
            await self.wait("pcm")
            self.assertFalse(any(e["event"] == "boundary" for e in self.log))
            event.set()
            await self.wait("boundary")
            self.assertEqual(
                [e["final"] for e in self.log if e["event"] == "pcm"],
                [False, False, True],
            )

    def test_echo(self):
        rng = np.random.default_rng(42)
        y = rng.integers(-8000, 8000, 48000, dtype="<i2")
        ref = Reference()
        ref.feed(y.tobytes())
        frame = y[::3][420:1444].tobytes()
        self.assertEqual(ref.guard(frame, True), bytes(len(frame)))
        other = y[2000:3024].tobytes()
        self.assertEqual(ref.guard(other, True), other)
        self.assertEqual(ref.guard(frame, False), frame)

    def test_quotas(self):
        game = Gaming()
        game.enabled = True

        def ask(n, priority="normal", t=0):
            return game.admit(
                SimpleNamespace(
                    source="game",
                    game="world",
                    scene="chat",
                    text=str(n),
                    priority=priority,
                ),
                t,
            )

        self.assertIsNone(ask(1))
        self.assertEqual(ask(1), "duplicate")
        self.assertIsNone(ask(2))
        self.assertIsNone(ask(3))
        self.assertEqual(ask(4), "rate")
        self.assertIsNone(ask(4, "high"))
        self.assertIsNone(ask(4, t=9))

    def test_visual_clock(self):
        bridge = Bridge(None)
        x = np.full(24000, 3000, "<i2").tobytes()
        a = dict(
            pcm_sha256=hashlib.sha256(x).hexdigest(),
            phones=[(0, 0.15, "a"), (0.15, 0.3, "b"), (0.3, 0.5, "sil")],
        )
        f = bridge.face
        for n, provider in enumerate(("baya", "tiny")):
            event = dict(
                generation=0,
                id=n + 1,
                provider=provider,
                plan=dict(activation=0.5, valence=0.3),
            )
            f.begin(event, x, a, {"a": "A", "b": "B"})
            self.assertEqual(len(f.tick(6800)["weights"]), 2)
            self.assertEqual(f.tick(6800, 2)["jaw"], 0)
            f.tick(6800, 3)
            self.assertEqual(f.tick(18000)["jaw"], 0)
            self.assertEqual(f.tick(24000, 6)["provider"], provider)
        f.begin(event, x)
        self.assertEqual(f.tick(8500)["alignment"], "pcm")
        bridge.accept(dict(event="stop", generation=1))
        self.assertEqual(bridge.terminal["jaw"], 0)
        with self.assertRaises(ValueError):
            f.begin(event, x)

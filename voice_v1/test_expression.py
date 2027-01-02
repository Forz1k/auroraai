import unittest
from dataclasses import replace

from .speech import Mood, Profile, conversational, expressive, lively
from .routing import capabilities, Request
from .session import Session
from .test_engine import Stub


class Expression(unittest.IsolatedAsyncioTestCase):
    profile = Profile(pace=105, gap=80, contour=.32, intensity=.85, emotion="дружелюбное")

    def test_lively_contrast(self):
        line = "Осторожно! Крипер за спиной! Я рядом."
        first, second, calm = lively(Mood(), line, self.profile)
        self.assertNotEqual(first.pulse[0], second.pulse[0])
        self.assertGreater(first.pulse[1], calm.pulse[1])
        self.assertLess(first.gap_ms, calm.gap_ms)
        muted = replace(self.profile, intensity=0)
        self.assertEqual(list(lively(Mood(), line, muted)), list(conversational(Mood(), line, muted)))

    def test_question_and_alarm(self):
        line = "А ты уверена? Почему ты так думаешь? Осторожно! Я рядом."
        ask, why, warn, calm = expressive(Mood(), line, self.profile)
        self.assertEqual([x.inflection for x in (ask, why, warn, calm)],
                         ["question", "open", "alert", "comfort"])
        self.assertGreater(ask.melody[-1], why.melody[-1])
        self.assertLess(warn.gap_ms, calm.gap_ms)
        self.assertGreater(warn.pace, calm.pace)
        self.assertLess(min(calm.melody), 0)

    def test_no_changes_when_disabled(self):
        for p in (replace(self.profile, adaptive=False), replace(self.profile, intensity=0)):
            text = "Да ладно, серьёзно? У нас получилось!"
            self.assertEqual(list(conversational(Mood(), text, p)), list(expressive(Mood(), text, p)))

    def test_control_limits(self):
        p = replace(self.profile, pace=115, gap=0, contour=0)
        a = next(expressive(Mood(), "Осторожно!", p))
        self.assertEqual((a.pace, a.gap_ms), (115, 0))
        self.assertFalse(any(a.melody))

    async def test_provider_and_session(self):
        host = Stub()
        host.voices = dict(baya=host, tiny=host, serena=host)
        self.assertEqual([k for k,v in capabilities(host).items() if "expressive" in v["modes"]], ["baya"])
        self.assertEqual([k for k,v in capabilities(host).items() if "lively" in v["modes"]], ["baya"])
        async def send(event):
            self.assertEqual(event["event"], "route")
        s = Session(host, send)
        try:
            await s.dispatch(dict(op="route", quality="expressive"))
            req = Request.make("Успели!", self.profile, "chat", s.provider, s.quality)
            parts = [p async for p in s.phrases(req)]
            self.assertEqual(parts[0].inflection, "joy")
        finally:
            await s.close()

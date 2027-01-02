"""Frame-level checks independent of VAD weights and audio devices."""

from collections import deque
import unittest

import numpy as np

from .listen import Gate


class Detector:
    def run(self, _, inputs):
        active = inputs["input"][0, -1] > .1
        return np.array(float(active)), inputs["state"]


class Endpoint(unittest.TestCase):
    speech = b"\x00\x20" * 512
    noise = b"\x01\x00" * 512
    silence = bytes(1024)

    def setUp(self):
        self.gate = gate = Gate.__new__(Gate)
        gate.net = Detector()
        gate.state = None
        gate.context = np.zeros((1, 64), "f")
        gate.pre = deque(maxlen=7)
        gate.threshold = .48
        gate.ptt = False
        gate.audio = bytearray()
        gate.pending = b""
        gate.flush()

    def test_late_quiet_frame(self):
        g = self.gate
        prefix = self.speech * 4 + self.noise * 9
        self.assertEqual(g.feed(prefix), [("start", None)])
        expected = prefix + self.silence * 6
        self.assertEqual(g.feed(self.silence * 5), [("candidate", expected)])
        self.assertEqual(g.feed(self.silence), [("final", expected)])

    def test_no_duplicate_decode_on_noise(self):
        pcm = self.speech * 5 + self.noise * 15
        self.assertEqual(self.gate.feed(pcm), [("start", None), ("final", pcm)])

    def test_pause_then_continuation(self):
        prefix = self.speech * 6 + self.silence * 14
        pcm = prefix + self.speech * 4 + self.silence * 15
        events = self.gate.feed(pcm)
        self.assertEqual([k for k, _ in events], ["start", "candidate", "candidate", "final"])
        self.assertNotEqual(events[1][1], pcm)
        self.assertEqual(events[-1][1], pcm)
        self.assertEqual(events[-2][1], pcm)

    def test_ptt_never_speculates(self):
        self.gate.ptt = True
        pcm = self.speech * 3 + self.silence * 16
        self.assertEqual(self.gate.feed(pcm), [("start", None)])
        self.assertEqual(self.gate.flush(), pcm)

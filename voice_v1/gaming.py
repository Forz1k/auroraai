"""Admission control applies only to opted-in game sessions."""

import time
from collections import deque


class Gaming:
    def __init__(self):
        self.enabled = False
        self.recent = deque(maxlen=32)

    def admit(self, r, now=None):
        if not self.enabled or r.source != "game":
            return
        t = time.perf_counter() if now is None else now
        high = r.priority == "high"
        key = r.game, r.scene, r.text, high
        if any(k == key and t - at < (0.7 if high else 4) for at, k in self.recent):
            return "duplicate"
        if sum(
            1 for at, k in self.recent if high == k[-1] and t - at < (2 if high else 8)
        ) >= (4 if high else 3):
            return "rate"
        self.recent.append((t, key))

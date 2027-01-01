"""Output-driven animation adapter. Timestamps refer to final PCM, never TTS wall time."""

import hashlib
import math
from bisect import bisect_right

import numpy as np


def intervals(pcm, alignment):
    if not alignment:
        return []
    if alignment.get("pcm_sha256") != hashlib.sha256(pcm).hexdigest():
        raise ValueError("different audio")
    rows = []
    for start, end, phone in alignment["phones"]:
        if not (0 <= start < end <= len(pcm) / 96000 + 0.001) or (
            rows and rows[-1][1] > start
        ):
            raise ValueError("invalid phone span")
        rows.append((start, end, phone))
    return rows


class Mirror:
    def __init__(self, pcm, generation, alignment=None, phone_map=None):
        self.samples = np.frombuffer(pcm, "<i2")
        self.gen = generation
        self.map = phone_map or {}
        self.rows = intervals(pcm, alignment)
        self.starts = [r[0] for r in self.rows]
        self.last = 0
        self.seq = 0
        self.ended = False
        self.level = 0.0

    def frame(self, played, kind=1, emotion=(0, 0)):
        if not self.last <= played <= len(self.samples) or self.ended:
            raise ValueError("playback order")
        elapsed = (played - self.last) / 48000
        self.seq += 1
        self.last = played
        self.ended = kind >= 6
        t = played / 48000
        win = self.samples[max(0, played - 960) : played].astype(float)
        rms = np.sqrt(np.mean(win**2)) / 32768 if len(win) else 0
        target = min(1.0, rms * 9)
        self.level = (
            self.level + (target - self.level) * (1 - math.exp(-elapsed / 0.024))
            if kind == 1 and rms > 0.004
            else 0.0
        )
        i = bisect_right(self.starts, t) - 1
        shape = {}
        if self.level and i >= 0 and t < self.rows[i][1]:
            a, b, phone = self.rows[i]
            if phone in ("sil", "sp", ""):
                self.level = 0.0
            elif phone in self.map:
                shape[self.map[phone]] = 1.0
                for j, dt in ((i - 1, t - a), (i + 1, b - t)):
                    if 0 <= j < len(self.rows) and dt < 0.045:
                        x, y, p = self.rows[j]
                        if p in self.map and min(abs(x - t), abs(y - t)) < 0.045:
                            weight = (0.045 - dt) / 0.09
                            shape[self.map[phone]] -= weight
                            shape[self.map[p]] = shape.get(self.map[p], 0) + weight
        return dict(
            wire=f"AUDIO {kind} {self.gen} {self.seq} {t:.9f} {len(self.samples) / 48000:.9f} {self.level:.6f}",
            weights=shape,
            jaw=self.level,
            emotion=emotion,
        )

"""Conservative guard against digital loopback, in addition to browser AEC."""

import time
import numpy as np


class Reference:
    def __init__(self):
        self.clear()

    def clear(self):
        self.samples = bytearray()
        self.until = 0

    def feed(self, pcm):
        self.samples.extend(np.frombuffer(pcm, "<i2")[::3].tobytes())
        if len(self.samples) > 32_000 * 32:
            del self.samples[: -32_000 * 32]

    def finish(self):
        self.until = time.monotonic() + 0.22

    def guard(self, data, playing):
        if not playing and time.monotonic() > self.until:
            self.clear()
            return data
        if not self.samples or len(self.samples) < len(data):
            return data
        # Correlate at 16 kHz. Avoid suppressing
        # mixed speech unless the reference explains nearly the entire frame.
        x = np.frombuffer(data, "<i2").astype("f")
        if np.dot(x, x) < len(x) * 90**2:
            return data
        from scipy.signal import correlate

        y = np.frombuffer(self.samples, "<i2").astype("f")
        r = correlate(y, x, mode="valid", method="fft")
        energy = np.r_[0, np.cumsum(y * y, dtype="d")]
        scores = r / np.sqrt((energy[len(x) :] - energy[: -len(x)] + 1) * np.dot(x, x))
        if np.max(abs(scores)) > 0.90:
            return bytes(len(data))
        return data

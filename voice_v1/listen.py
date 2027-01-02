"""Endpoint detector. Consumes mono s16le at 16 kHz, no device access."""

import re
from collections import deque
from importlib.metadata import distribution

import numpy as np


def wake(text):
    return re.match(r"^\s*(?:(?:эй|слушай|привет)[, ]+)?аврора\b[,.!? ]*", text, re.I)


class Gate:
    END_FRAMES = 15
    EARLIEST = 6
    LATEST = 12

    def __init__(self, threshold=0.48, ptt=False):
        import onnxruntime as ort

        opt = ort.SessionOptions()
        opt.intra_op_num_threads = opt.inter_op_num_threads = 1
        path = distribution("silero-vad").locate_file("silero_vad/data/silero_vad.jit")
        self.net = ort.InferenceSession(
            str(path.with_suffix(".onnx")),
            sess_options=opt,
            providers=["CPUExecutionProvider"],
        )
        self.state = np.zeros((2, 1, 128), "f")
        self.context = np.zeros((1, 64), "f")
        self.threshold, self.ptt = threshold, ptt
        self.pre = deque(maxlen=7)
        self.count = self.silent = 0
        self.speculated = False
        self.audio = bytearray()
        self.pending = b""

    def feed(self, data):
        self.pending += data
        events = []
        while len(self.pending) >= 1024:
            chunk, self.pending = self.pending[:1024], self.pending[1024:]
            x = np.frombuffer(chunk, "<i2").astype("f")[None, :] / 32768
            prob, self.state = self.net.run(
                None,
                dict(
                    input=np.concatenate([self.context, x], axis=1),
                    state=self.state,
                    sr=np.array(16000, dtype=np.int64),
                ),
            )
            self.context = x[:, -64:]
            active = self.ptt or prob.item() >= self.threshold
            self.count = self.count + 1 if active else 0
            self.silent = 0 if active else self.silent + 1
            if active:
                self.speculated = False
            if not self.audio:
                self.pre.append(chunk)
                if self.count >= (1 if self.ptt else 3):
                    self.audio.extend(b"".join(self.pre))
                    self.pre.clear()
                    events.append(("start", None))
            else:
                self.audio.extend(chunk)
                if self.silent >= self.END_FRAMES or len(self.audio) >= 32000 * 18:
                    events.append(("final", self.flush()))
                elif (
                    not self.ptt
                    and not self.speculated
                    and self.EARLIEST <= self.silent <= self.LATEST
                    and not np.any(x)
                ):
                    # Wait for digital silence before predicting a zero tail.
                    # At most one candidate per pause. Final PCM still has to match exactly.
                    remaining = (self.END_FRAMES - self.silent) * len(chunk)
                    events.append(("candidate", bytes(self.audio) + bytes(remaining)))
                    self.speculated = True
                elif self.silent == 0 and len(self.audio) % (1024 * 36) == 0:
                    events.append(("partial", bytes(self.audio)))
        return events

    def flush(self):
        data = bytes(self.audio)
        self.audio.clear()
        self.speculated = False
        self.count = self.silent = 0
        return data

"""Public FLEURS negatives through real VAD and offline decoding."""

import json
import sys
import time
from pathlib import Path

import numpy as np
from stt_compare import examples

from .listen import Gate, wake
from .local import Decoder


def main():
    report = {}
    for name in ("giga", "zip", "vosk"):
        engine = Decoder(Path(sys.argv[1]), name)
        lat = []
        tot = hits = 0
        for uid, _, ref, x in examples():
            assert not wake(ref)
            gate = Gate()
            tot += len(x) / 16000
            pcm = np.clip(x * 32767, -32768, 32767).astype("<i2").tobytes() + bytes(
                32000
            )
            for i in range(0, len(pcm), 2048):
                for kind, data in gate.feed(pcm[i : i + 2048]):
                    if kind == "final":
                        t = time.monotonic()
                        hits += bool(wake(engine.decode(data)))
                        lat.append(time.monotonic() - t)
        report[name] = dict(
            negativeSec=tot,
            falseActivations=hits,
            segments=len(lat),
            decodeSecP50_95_99=np.percentile(lat, [50, 95, 99]).tolist(),
        )
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()

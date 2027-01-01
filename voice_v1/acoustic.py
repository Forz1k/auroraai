"""Descriptive waveform checks, not MOS or speaker verification."""

import hashlib
import json
import sys
import wave
from pathlib import Path

import numpy as np
import parselmouth

from .local import Decoder, downsample


def main(src, root):
    model = Decoder(root, "zip")
    rows = {}
    for path in sorted(src.glob("*.wav")):
        with wave.open(str(path)) as w:
            assert (w.getframerate(), w.getsampwidth(), w.getnchannels()) == (
                48000,
                2,
                1,
            )
            raw = w.readframes(w.getnframes())
            assert len(raw) == w.getnframes() * 2
        x = np.frombuffer(raw, "<i2").astype("f") / 32768
        assert np.isfinite(x).all() and abs(x).max() > 0.02
        row = dict(
            durationSec=len(x) / 48000,
            pcmSha256=hashlib.sha256(raw).hexdigest(),
            peak=float(abs(x).max()),
            nearFullScaleSamples=int((abs(x) > 0.999).sum()),
        )
        if path.name.startswith("take"):
            f = (
                parselmouth.Sound(x, sampling_frequency=48000)
                .to_pitch(pitch_floor=100, pitch_ceiling=500)
                .selected_array["frequency"]
            )
            row.update(
                f0HzP10_50_90=np.percentile(f[f > 0], [10, 50, 90]).tolist(),
                zipHyp=model.decode(downsample(raw)),
            )
        rows[path.name] = row
    print(json.dumps(rows, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))

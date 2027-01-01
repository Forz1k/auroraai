"""Experimental, distinct synthetic voice. No hub requests during inference."""

import hashlib
from pathlib import Path
import numpy as np

FILES = {
    "model.json": "7d2e5e81352cc4bf84dad569dc52ce5d1e444e3010685564bdb68b38c68d5ee7",
    "model.onnx": "52427c7cba5cd0ae92634d93fd52ed7fb42935617bb3393f0d89a9d069210f42",
}
URL = "https://huggingface.co/vlapky/tiny-voca-ru/resolve/932c7067d651b3fbe828d888c6c2f329fde34c83/onnx/"


class Tiny:
    identity = "Tiny Voca RU · F (эксперимент)"
    sha = FILES["model.onnx"]
    align = None

    def __init__(self, root):
        from tiny_voca_ru.infer import OnnxSynthesizer
        import onnxruntime as ort

        model = Path(root) / "tiny" / "onnx"
        for name, digest in FILES.items():
            if hashlib.sha256((model / name).read_bytes()).hexdigest() != digest:
                raise ValueError("tiny model mismatch")
        self.tts = OnnxSynthesizer(model / "model.onnx")
        opt = ort.SessionOptions()
        opt.intra_op_num_threads = opt.inter_op_num_threads = 1
        self.tts.session = ort.InferenceSession(
            str(model / "model.onnx"),
            sess_options=opt,
            providers=["CPUExecutionProvider"],
        )

    def render(self, p):
        from scipy.signal import resample_poly

        r = self.tts.synthesize(
            p.text, voice="F", stress="lite", speed=p.pace / 100, seed=42
        )
        if (
            r.sample_rate != 24000
            or not 2400 <= len(r.audio) <= 1440000
            or not np.isfinite(r.audio).all()
        ):
            raise ValueError("tiny PCM")
        pcm = (
            np.clip(np.rint(resample_poly(r.audio, 2, 1) * 32767), -32768, 32767)
            .astype("<i2")
            .tobytes()
        )
        return pcm, dict(mode="tiny_onnx", nativeRate=24000, words=[], focus=[])

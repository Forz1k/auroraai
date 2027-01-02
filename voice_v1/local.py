"""Private, CPU-only providers. Each synthesis call runs on a single serial worker."""

import difflib
import json
from pathlib import Path

import numpy as np
from voice_a import MODEL_SHA, VoiceA
from voice_prosody_worker import align_focus, collect, nrm, plan_for, postprocess

MODELS = {
    "vosk": "vosk-model-small-ru-0.22",
    "giga": "sherpa-onnx-nemo-ctc-giga-am-v3-russian-2025-12-16",
    "zip": "sherpa-onnx-zipformer-ru-int8-2025-04-20",
}


class Decoder:
    def __init__(self, root, name, threads=1):
        self.name = name
        folder = Path(root) / MODELS[name]
        if name == "vosk":
            import vosk

            vosk.SetLogLevel(-1)
            self.model = vosk.Model(str(folder))
        else:
            import sherpa_onnx as sh

            params = dict(tokens=str(folder / "tokens.txt"), num_threads=threads)
            if name == "giga":
                self.model = sh.OfflineRecognizer.from_nemo_ctc(
                    model=str(folder / "model.int8.onnx"), **params
                )
            else:
                self.model = sh.OfflineRecognizer.from_transducer(
                    encoder=str(folder / "encoder.int8.onnx"),
                    decoder=str(folder / "decoder.onnx"),
                    joiner=str(folder / "joiner.int8.onnx"),
                    **params,
                )

    def decode(self, pcm):
        if self.name == "vosk":
            return " ".join(w["word"] for w in self.words(pcm))
        stream = self.model.create_stream()
        stream.accept_waveform(16000, np.frombuffer(pcm, "<i2").astype("f") / 32768)
        self.model.decode_stream(stream)
        return stream.result.text.strip()

    def words(self, pcm):
        import vosk

        rec = vosk.KaldiRecognizer(self.model, 16000)
        rec.SetWords(True)
        out = []
        for i in range(0, len(pcm), 8000):
            if rec.AcceptWaveform(pcm[i : i + 8000]):
                out.extend(json.loads(rec.Result()).get("result", []))
        return out + json.loads(rec.FinalResult()).get("result", [])


def downsample(pcm):
    from scipy.signal import resample_poly

    return (
        np.clip(
            resample_poly(np.frombuffer(pcm, "<i2").astype("f"), 1, 3), -32768, 32767
        )
        .astype("<i2")
        .tobytes()
    )


class Baya:
    identity = "Voice A · Silero v5_6_ru / baya"
    sha = MODEL_SHA

    def __init__(self, root, threads=2):
        self.engine = VoiceA(Path(root) / "v5_6_ru.pt", threads)
        self.align = (
            Decoder(root, "vosk") if (Path(root) / MODELS["vosk"]).is_dir() else None
        )

    def render(self, p):
        pcm = bytes(collect(self.engine, p.text, p.pace))
        info = {"mode": "rate", "focus": [], "words": []}
        if not (p.contour or p.focus):
            return pcm, info
        try:
            spans = []
            plan = plan_for(p.text) if p.focus else None
            wanted = bool(plan and any(part["accents"] for part in plan["phrases"]))
            if not wanted and not p.contour:
                return pcm, info
            if wanted:
                if not self.align:
                    raise ValueError("no aligner")
                words = self.align.words(downsample(pcm))
                spans, wanted = align_focus(plan, words, len(pcm) / 96000)
                info["requested"] = wanted
                for _, _, a in spans:
                    for k, base in [
                        ("duration_scale_permille", 1000),
                        ("relative_pitch_cents", 0),
                        ("relative_intensity_tenths_db", 0),
                    ]:
                        a[k] = base + round((a[k] - base) * p.focus)
                if not (spans or p.contour):
                    info.update(mode="no_match", words=words)
                    return pcm, info
            y = postprocess(
                pcm, {"controls": {"base_rate_pct": 100}}, spans,
                contour_gain=p.contour, melody=getattr(p, "melody", ()),
                pulse=getattr(p, "pulse", ()),
            )
            if not 0.88 <= len(y) / len(pcm) <= 1.22:
                raise ValueError("duration drift")
            if wanted:
                new = self.align.words(downsample(y))

                def norm(items):
                    return [nrm(w["word"]) for w in items]

                if (
                    not new
                    or difflib.SequenceMatcher(
                        a=norm(words), b=norm(new), autojunk=False
                    ).ratio()
                    < 0.90
                ):
                    info.update(mode="drift_rejected", words=words)
                    return pcm, info
                info["words"] = new
            info.update(mode="psola", focus=[a["source"] for _, _, a in spans])
            return y, info
        except Exception as exc:
            info.update(mode="rate_fallback", reason=type(exc).__name__)
            return pcm, info

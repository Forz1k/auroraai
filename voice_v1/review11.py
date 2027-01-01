"""Build the offline player and measure unmodified WAVs, without embedding a blind key in filenames."""

import json, sys, wave, hashlib
from pathlib import Path
import numpy as np
from .audition11 import LINES

META = {
    "plain": (
        "Контроль · A",
        "RECONSTRUCTED · Baya 100%, пауза 90 мс, без PSOLA. Исходная запись A не найдена.",
    ),
    "v10": (
        "Комбинация · 1.0",
        "Voice A · 104%, фокус 0,85, контур 0,45. Сравнительный вариант без оценки владельца.",
    ),
    "flow": (
        "Разговор · 1.1",
        "NEW EXPERIMENT · Baya, база 107%, контекстный темп и паузы без PSOLA.",
    ),
    "focus": (
        "Акценты · 1.1",
        "NEW EXPERIMENT · Baya, база 105%, мягкий контур и выборочные акценты PSOLA.",
    ),
    "evening": (
        "Вечер · 1.1",
        "NEW EXPERIMENT · Baya, база 104%, спокойная подача и более длинные паузы.",
    ),
    "serena": (
        "Serena · 0.6B",
        "NEW EXPERIMENT · Qwen3-TTS CustomVoice, русский, без инструкций. Связь с B4 не установлена.",
    ),
}
V10 = dict(meeting="scene01_0", danger="scene11_0", sample="take9", long="scene03_1")


def clips(folder):
    for key in META:
        for line in LINES:
            name = folder / "takes11" / (key + "-" + line + ".wav")
            if key == "serena":
                name = folder / "q_audio" / (line + ".wav")
            if key == "v10":
                name = folder / "takes" / (V10[line] + ".wav")
            yield key, line, name


def build(folder, dest):
    scenes = {
        key: dict(label=label, text=LINES[key])
        for key, label in zip(
            LINES, ("Встреча", "Опасность", "Разговор", "Технический ответ")
        )
    }
    data = {k: dict(label=a, desc=b, clips={}) for k, (a, b) in META.items()}
    (dest / "audio").mkdir(parents=True, exist_ok=True)
    for k, line, path in clips(folder):
        raw = path.read_bytes()
        uid = hashlib.sha256(raw).hexdigest()
        with wave.open(str(path)) as w:
            assert (w.getframerate(), w.getnchannels(), w.getsampwidth()) == (
                48000,
                1,
                2,
            )
            x = np.frombuffer(w.readframes(w.getnframes()), "<i2").astype("f") / 32768
        rms = np.sqrt((x[: len(x) // 960 * 960].reshape(-1, 960) ** 2).mean(axis=1))
        power = float(np.sqrt((rms[rms > rms.max() * 0.08] ** 2).mean()))
        assert np.isfinite(power) and power > 0
        target = "audio/" + uid[:20] + ".wav"
        (dest / target).write_bytes(raw)
        data[k]["clips"][line] = dict(path=target, volume=power)
    for line in LINES:
        group = [v["clips"][line] for v in data.values()]
        level = min(c["volume"] for c in group)
        for c in group:
            c["volume"] = round(level / c["volume"], 5)
    template = Path(__file__).with_name("review11.html").read_text(encoding="utf8")
    content = json.dumps(
        dict(scenes=scenes, voices=list(data.values())), ensure_ascii=False
    )
    (dest / "START.html").write_text(
        template.replace("__AUDITION__", content), encoding="utf8"
    )


def check(folder, models):
    import parselmouth
    from stt_score import score
    from .local import Decoder, downsample

    decoder = Decoder(models, "zip")
    for k, line, path in clips(folder):
        snd = parselmouth.Sound(str(path))
        f = snd.to_pitch(pitch_floor=100, pitch_ceiling=500).selected_array["frequency"]
        x = snd.values[0]
        with wave.open(str(path)) as w:
            pcm = w.readframes(w.getnframes())
        hyp = decoder.decode(downsample(pcm))
        ref = LINES[line]
        print(
            json.dumps(
                dict(
                    profile=k,
                    line=line,
                    hyp=hyp,
                    ref=ref,
                    duration=snd.duration,
                    sha256=hashlib.sha256(path.read_bytes()).hexdigest(),
                    clipped=int((abs(x) >= 0.9999).sum()),
                    edges=float(max(abs(x[0]), abs(x[-1]))),
                    f0=np.percentile(f[f > 0], [10, 50, 90]).tolist(),
                    **score([dict(hyp=hyp, ref=ref)], True),
                ),
                ensure_ascii=False,
            ),
            flush=True,
        )


if __name__ == "__main__":
    {"build": build, "check": check}[sys.argv[1]](*map(Path, sys.argv[2:]))

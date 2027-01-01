"""Private, offline Russian ASR evaluation. Uses public FLEURS and generated controls."""

import csv, io, json, sys, tarfile, time, wave
from pathlib import Path
import psutil, numpy as np
from scipy.signal import resample_poly
from faster_whisper.audio import decode_audio
from .local import Decoder, downsample
from .listen import wake
from .speech import normalize

COMMANDS = [
    "Аврора, остановись.",
    "Открой карту.",
    "Сколько железа осталось?",
    "Поставь факел рядом с верстаком.",
    "У меня в Minecraft упал FPS.",
    "Переключи Discord на наушники.",
    "Слушай, по-моему, мы уже были у этой реки.",
    "Осторожно! Отойди от стены!",
]


def examples(root):
    labels = {
        r[1]: r[2]
        for r in csv.reader((root / "test.tsv").open(encoding="utf8"), delimiter="\t")
    }
    n = 0
    with tarfile.open(root / "test.tar.gz", mode="r|gz") as archive:
        for obj in archive:
            if not obj.isfile():
                continue
            key = Path(obj.name).name
            yield (
                key,
                labels[key],
                decode_audio(
                    io.BytesIO(archive.extractfile(obj).read()), sampling_rate=16000
                ),
            )
            n += 1
            if n == 36:
                return


def wav(path):
    with wave.open(str(path)) as w:
        return (
            np.frombuffer(downsample(w.readframes(w.getnframes())), "<i2").astype("f")
            / 32768
        )


def mix(x, mask, snr=8):
    bg = np.resize(mask, len(x))
    y = x + bg * np.std(x) / (np.std(bg) * 10 ** (snr / 20))
    return y / max(1, np.max(abs(y)))


def controls(folder):
    rng = np.random.default_rng(42)
    echo = wav(folder / "command7.wav")
    # Reproducible, generated offline in memory. An original arpeggio with an electronic kick.
    t = np.arange(16000 * 8) / 16000
    beat = t % 0.25
    hz = np.array(
        [185, 277, 349, 415, 196, 330, 370, 494, 220, 294, 392, 440, 165, 277, 330, 494]
    )[np.floor(t * 4).astype(int) % 16]
    music = np.exp(-5 * beat) * np.sin(2 * np.pi * hz * beat) + 0.55 * np.exp(
        -12 * (t % 0.5)
    ) * np.sin(2 * np.pi * 62 * t)
    noise = rng.normal(size=len(t))
    game = noise * np.exp(-28 * (t % 0.42)) + 0.35 * np.sin(
        2 * np.pi * 780 * t
    ) * np.exp(-12 * (t % 1.3))
    for i, text in enumerate(COMMANDS):
        x = wav(folder / f"command{i}.wav")
        ref = normalize(text)
        for tag, y in [
            ("clean", x),
            ("fast", resample_poly(x, 4, 5)),
            ("quiet", x * 0.1),
            ("white8", mix(x, noise)),
            ("music8", mix(x, music)),
            ("game8", mix(x, game)),
            ("aurora8", mix(x, echo)),
        ]:
            if tag == "aurora8" and i == 7:
                continue
            yield tag, str(i), ref, y


def main(models, folder):
    # Reuse V1 scoring, avoiding its top-level report writer.
    from stt_score import score

    data = [("fleurs", *item) for item in examples(Path("target/stt-input"))] + list(
        controls(folder)
    )
    for name in ("zip", "giga", "vosk"):
        start = time.perf_counter()
        engine = Decoder(models, name)
        load = time.perf_counter() - start
        rows = {}
        for tag, key, ref, x in data:
            pcm = np.clip(x * 32767, -32768, 32767).astype("<i2").tobytes()
            t = time.perf_counter()
            hyp = engine.decode(pcm)
            rows.setdefault(tag, []).append(
                dict(
                    ref=ref,
                    hyp=hyp,
                    id=key,
                    sec=time.perf_counter() - t,
                    duration=len(x) / 16000,
                )
            )
        for tag, group in rows.items():
            durations = [r["sec"] for r in group]
            total = sum(r["duration"] for r in group)
            print(
                json.dumps(
                    dict(
                        model=name,
                        load=load,
                        rss=psutil.Process().memory_info().rss,
                        corpus=tag,
                        n=len(group),
                        duration=total,
                        rtf=sum(durations) / total,
                        sec=np.percentile(durations, [50, 95, 99]).tolist(),
                        falseWake=sum(
                            bool(wake(r["hyp"])) and not wake(r["ref"]) for r in group
                        ),
                        **score(group, True),
                    )
                ),
                flush=True,
            )
        del engine


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))

import json
import platform
import sys
import time
from dataclasses import asdict, replace
from pathlib import Path

from voice_a import write_wav

from .corpus import DIALOGUES, PROMPTS
from .local import Baya
from .speech import Mood, Profile, normalize

BASE = Profile(adaptive=False)
VARIANTS = [
    ("Контроль", BASE),
    ("Темп −", replace(BASE, pace=96)),
    ("Темп +", replace(BASE, pace=111)),
    ("Короткие паузы", replace(BASE, gap=15)),
    ("Длинные паузы", replace(BASE, gap=280)),
    ("Мелодика", replace(BASE, contour=0.8)),
    ("Локальные акценты", replace(BASE, focus=1)),
    ("Спокойная подача", Profile(emotion="спокойное", intensity=1)),
    ("Живая подача", Profile(emotion="воодушевлённое", intensity=1)),
    (
        "Комбинация",
        Profile(contour=0.45, focus=0.85, emotion="дружелюбное", intensity=0.9),
    ),
]
SERIES = [
    ("Темп", 1, 2),
    ("Паузы", 3, 4),
    ("Мелодика", 0, 5),
    ("Акценты", 0, 6),
    ("Подача", 7, 8),
    ("Вместе", 0, 9),
]
SAMPLE = "Илья, привет! Как у тебя сегодня дела? Не спеши. Я рядом. Получилось! И даже без перезагрузки."


def main(root, out):
    out.mkdir(parents=True, exist_ok=True)
    t = time.perf_counter()
    engine = Baya(root)
    report = dict(
        platform=platform.platform(),
        load=time.perf_counter() - t,
        sha=engine.sha,
        variants=[],
        dialogues=[],
    )

    def render(text, profile, mood):
        buf = bytearray()
        rows = []
        for p in mood.plan(normalize(text), profile):
            t = time.perf_counter()
            pcm, info = engine.render(p)
            dt = time.perf_counter() - t
            rows.append(
                dict(
                    plan=asdict(p),
                    mode=info["mode"],
                    focus=info["focus"],
                    s=dt,
                    audio=len(pcm) / 96000,
                )
            )
            buf.extend(pcm)
            buf.extend(bytes(96 * p.gap_ms))
        return bytes(buf), rows

    def save(name, pcm):
        write_wav(str(out / (name + ".wav")), [pcm])
        print(name, len(pcm) / 96000, flush=True)

    for i, (name, profile) in enumerate(VARIANTS):
        pcm, rows = render(SAMPLE, profile, Mood())
        save(f"take{i}", pcm)
        report["variants"].append(dict(name=name, profile=asdict(profile), rows=rows))
    (out / "variants.json").write_text(
        json.dumps(report["variants"], ensure_ascii=False, indent=2), encoding="utf8"
    )
    for i, (_, short, long) in enumerate(PROMPTS):
        for j, text in enumerate((short, long)):
            pcm, rows = render(text, VARIANTS[9][1], Mood())
            save(f"scene{i + 1:02d}_{j}", pcm)
    for i, script in enumerate(DIALOGUES):
        buf = bytearray()
        log = []
        for cue, index in script:
            cueOffset = len(buf) / 96000
            buf.extend(bytes(96 * 3800))
            segment = (out / f"scene{index + 1:02d}_1.wav").read_bytes()[44:]
            log.append(dict(at=cueOffset, user=cue, aurora=PROMPTS[index][2]))
            buf.extend(segment)
        save(f"dialog{i + 1}", buf)
        report["dialogues"].append(log)
    (out / "audition.json").write_text(
        json.dumps(report, ensure_ascii=False, indent=2), encoding="utf8"
    )


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))

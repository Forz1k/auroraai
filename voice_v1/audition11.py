"""Private comparisons. Never overwrite historical recordings."""

import sys, hashlib, time, json
from dataclasses import asdict, replace
from pathlib import Path
from voice_a import write_wav
from .local import Baya
from .speech import Profile, Mood, normalize, conversational
from .audition import SAMPLE
from .corpus import PROMPTS
from .stt11 import COMMANDS

LINES = {
    "meeting": PROMPTS[0][1],
    "danger": PROMPTS[10][1],
    "sample": SAMPLE,
    "long": PROMPTS[2][2],
}
PROFILES = {
    "plain": Profile(pace=100, gap=90, adaptive=False),
    "flow": Profile(pace=107, gap=65, emotion="заинтересованное", intensity=0.8),
    "focus": Profile(
        pace=105,
        gap=80,
        emotion="дружелюбное",
        intensity=0.85,
        contour=0.32,
        focus=0.78,
    ),
    "evening": Profile(
        pace=104, gap=122, emotion="спокойное", intensity=0.65, contour=0.2
    ),
}


def main(models, out):
    out.mkdir(parents=True, exist_ok=False)
    tts = Baya(models, 1)

    def render(name, phrases):
        waves = []
        start = time.perf_counter()
        evidence = []
        for p in phrases:
            t = time.perf_counter()
            audio, info = tts.render(p)
            evidence.append(
                dict(
                    phrase=asdict(p),
                    mode=info["mode"],
                    focus=info["focus"],
                    sec=time.perf_counter() - t,
                    duration=len(audio) / 96000,
                )
            )
            waves.append(audio)
            waves.append(bytes(96 * p.gap_ms))
        path = out / (name + ".wav")
        write_wav(str(path), waves[:-1])
        print(
            json.dumps(
                dict(
                    name=name,
                    elapsed=time.perf_counter() - start,
                    sha256=hashlib.sha256(path.read_bytes()).hexdigest(),
                    segments=evidence,
                ),
                ensure_ascii=False,
            ),
            flush=True,
        )

    for i, text in enumerate(COMMANDS):
        render(f"command{i}", Mood().plan(normalize(text), Profile()))
    for key, p in PROFILES.items():
        for scene, text in LINES.items():
            mood = Mood()
            context = "danger" if scene == "danger" else "chat"
            render(key + "-" + scene, conversational(mood, normalize(text), p, context))


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))

"""Generate offline blind review from freshly rendered WAVs. Requires FFmpeg."""

import hashlib
import json
import random
import re
import subprocess
import sys
import wave
from pathlib import Path

import numpy as np
from voice_a import write_wav

from .audition import SERIES


def build(source, out):
    out.mkdir(exist_ok=True, parents=True)
    records = json.loads((source / "variants.json").read_text(encoding="utf-8"))
    data = []
    for i, rec in enumerate(records):
        path = source / f"take{i}.wav"
        scan = subprocess.run(
            [
                "ffmpeg",
                "-hide_banner",
                "-nostats",
                "-i",
                str(path),
                "-af",
                "ebur128=peak=true",
                "-f",
                "null",
                "-",
            ],
            capture_output=True,
            check=True,
        )
        lufs = float(re.findall(rb"I:\s+(-?[0-9.]+) LUFS", scan.stderr)[-1])
        with wave.open(str(path)) as w:
            pcm = np.frombuffer(w.readframes(w.getnframes()), "<i2").astype("f")
        gain = min(-24 - lufs, 20 * np.log10(30000 / max(abs(pcm))))
        audio = np.round(pcm * 10 ** (gain / 20)).astype("<i2").tobytes()
        filename = hashlib.sha256(audio).hexdigest()[:14] + ".wav"
        write_wav(str(out / filename), [audio])
        data.append(
            dict(
                name=rec["name"],
                profile=rec["profile"],
                file=filename,
                originalLUFS=lufs,
                gain=float(gain),
            )
        )
    assert len(set(d["file"] for d in data)) == 10
    rounds = list(SERIES)
    random.SystemRandom().shuffle(rounds)
    js = json.dumps(dict(rounds=rounds, takes=data), ensure_ascii=False)
    (out / "START.html").write_text(
        Path(__file__)
        .with_name("review.html")
        .read_text(encoding="utf8")
        .replace("__DATA__", js),
        encoding="utf8",
    )
    (out / "ПРОЧТИ.txt").write_text(
        """Распакуйте всю папку и откройте START.html в Edge или Chrome без интернета.
Шесть пар, десять вариантов одной реплики. Слушайте на одной громкости. Обе дорожки нужно дослушать. Комментарии остаются в памяти вкладки до экспорта. После всех решений появится таблица, сохраните JSON. Перед повтором выгрузите оценки.
Это исследование подачи другого документированного профиля проекта. Происхождение B4 не установлено. Результат не утверждает и не заменяет B4.
Только частная некоммерческая проверка. Голос создан локально, дорожки приведены к общей целевой громкости −24 LUFS с ограничением пика. Случайный порядок A/B скрыт только в интерфейсе. Веса отсутствуют.
Атрибуция исходной модели и условия для технического аудита после выбора см. в конце документа.
"""
        + "\n" * 70
        + """Silero Models, Silero Team, https://github.com/snakers4/silero-models · v5_6_ru, baya · CC BY-NC 4.0 https://creativecommons.org/licenses/by-nc/4.0/ · синтез нового текста, обработка пауз, темпа, акцентов и громкости.""",
        encoding="utf-8-sig",
    )


if __name__ == "__main__":
    build(Path(sys.argv[1]), Path(sys.argv[2]))

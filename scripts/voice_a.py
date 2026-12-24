"""Private, local Voice A evaluation. No downloads, microphone, network or model substitution."""
from __future__ import annotations

import argparse
import collections
import dataclasses
import hashlib
import io
import json
import re
import sys
import tempfile
import time
import unicodedata
import wave
from pathlib import Path
from xml.sax.saxutils import escape

MODEL_SHA = "04cc9b1d08ce38bcaa9d02c488d80d3e6806d17f7eaa7c95982f36a3cbf50b2e"
MODEL_BYTES = 147664410
SAMPLE_RATE = 48000
PUBLIC_CUES = frozenset(("Готово.", "Слушаю.", "Микрофон выключен.", "Таймер завершён."))
# Pace percentage and inserted inter-sentence pause (ms). No pitch shift, timbre
# change, emotional accuracy claim or random speaker embeddings.
STYLES = {
    "neutral": (100, 120), "friendly": (104, 150), "calm": (94, 210),
    "serious": (99, 170), "joyful": (107, 115), "night": (92, 245),
    "brief": (111, 85),
}
# The Windows Russian system voice uses the same reviewed technical dictionary.
# The Rust private worker bootstraps the *same* reviewed source and lexicon
# bytes from its compiled binary, not a mutable on-disk script path.
_lexicon_source = globals().get("_AURORA_LEXICON_TEXT")
if _lexicon_source is None:
    _lexicon_source = (Path(__file__).resolve().parents[1] /
        "crates/aurora-voice/src/pronounce-ru.tsv").read_text(encoding="utf-8")
LEXICON = dict(line.split("\t", 1) for line in _lexicon_source.splitlines())
TERMS = re.compile(r"(?<![\w/.:@\\-])(?:" + "|".join(re.escape(k) for k in sorted(LEXICON, key=len, reverse=True))
                   + r")(?![\w/:@\\-]|\.\w)", re.IGNORECASE)
LOOKUP = {k.casefold(): v for k, v in LEXICON.items()}
ABBREVIATIONS = frozenset(["г", "ул", "стр", "рис", "им", "т", "д", "п", "напр"])
INPUT_LIMIT = 8000
MAX_SEGMENTS = 96
MAX_SEGMENT_CHARS = 320


def spoken_text(text: str) -> str:
    if not isinstance(text, str) or not text.strip() or len(text.encode("utf-8")) > INPUT_LIMIT:
        raise ValueError("Text must contain 1–8000 UTF-8 bytes")
    if any(unicodedata.category(c) in ("Cc", "Cs") and c not in "\t\n\r" for c in text):
        raise ValueError("Control characters")
    text = unicodedata.normalize("NFC", text)
    return TERMS.sub(lambda m: LOOKUP[m[0].casefold()], text)


def segments(text: str) -> list[str]:
    """Break on completed sentences or bounded word groups, not initials/decimals."""
    text = spoken_text(text).strip()
    parts, start = [], 0
    for m in re.finditer(r'[.!?…]+[»”"\)\]]*(?=\s|$)|\n+', text):
        if m[0] == ".":
            last = re.search(r"([^\W\d_]+)$", text[start:m.start()])
            if last and (last[1].casefold() in ABBREVIATIONS or
                         (len(last[1]) == 1 and last[1].isupper())):
                continue
        chunk = text[start:m.end()].strip()
        if chunk:
            parts.append(chunk)
        start = m.end()
    if text[start:].strip():
        parts.append(text[start:].strip())
    result = []
    for part in parts:
        while len(part) > MAX_SEGMENT_CHARS:
            cut = part.rfind(" ", 0, MAX_SEGMENT_CHARS + 1)
            if cut < 1:
                raise ValueError("Word too long for speech; provide a shorter phrase")
            result.append(part[:cut].rstrip())
            part = part[cut:].lstrip()
        if part:
            result.append(part)
    if not result or len(result) > MAX_SEGMENTS:
        raise ValueError("Too many segments")
    return result


@dataclasses.dataclass(frozen=True)
class Delivery:
    style: str = "neutral"
    pace: int | None = None

    def params(self):
        if self.style not in STYLES:
            raise ValueError("Unknown speech style")
        pace, pause_ms = STYLES[self.style]
        if self.pace is not None:
            pace = self.pace
        if type(pace) is not int or not 85 <= pace <= 115:
            raise ValueError("Pace must be an integer between 85 and 115 percent")
        return pace, pause_ms


def mark_up(chunk, pace):
    # User input never becomes SSML markup, attributes, file names or commands.
    return f'<speak><prosody rate="{pace}%">{escape(chunk)}</prosody></speak>'


def load_verified(path):
    # Torch package deserialization can execute code. Do NOT load arbitrary weights:
    # copy the exact accepted package to a private temporary file and verify those
    # bytes before deserialization, not an earlier read of the same path.
    import torch
    h = hashlib.sha256()
    size = 0
    with open(path, "rb") as source, tempfile.TemporaryFile() as sealed:
        while piece := source.read(1024 * 1024):
            size += len(piece)
            if size > MODEL_BYTES:
                raise ValueError("Unexpected model size")
            h.update(piece)
            sealed.write(piece)
        if size != MODEL_BYTES or h.hexdigest() != MODEL_SHA:
            raise ValueError("Not the accepted Voice A model")
        sealed.seek(0)
        return torch.package.PackageImporter(sealed).load_pickle("tts_models", "model")


class CueCache:
    def __init__(self, budget=4 << 20):
        if type(budget) is not int or not 0 <= budget <= 32 << 20:
            raise ValueError("Cache budget 0–32 MiB")
        self.budget, self.size, self.entries = budget, 0, collections.OrderedDict()

    def get(self, k):
        if k not in self.entries:
            return None
        self.entries.move_to_end(k)
        return self.entries[k]

    def put(self, k, v):
        if k[0] not in PUBLIC_CUES or not v or len(v) > self.budget:
            return
        old = self.entries.pop(k, None)
        self.size -= len(old or b"")
        while self.size + len(v) > self.budget:
            self.size -= len(self.entries.popitem(last=False)[1])
        self.entries[k] = v
        self.size += len(v)


def joined_edges(pcm, trim_front, trim_back):
    """Remove only continuous near-silence at interior boundaries; retain 30 ms guard."""
    import numpy as np
    x = np.frombuffer(pcm, dtype="<i2")
    active = np.flatnonzero((x < -18) | (x > 18))
    if not len(active):
        return pcm
    guard = SAMPLE_RATE * 30 // 1000
    start = max(0, int(active[0]) - guard) if trim_front else 0
    end = min(len(x), int(active[-1]) + 1 + guard) if trim_back else len(x)
    return pcm[start * 2:end * 2]


class VoiceA:
    def __init__(self, path, threads=1, cache_bytes=4 << 20):
        import torch
        if threads not in (1, 2, 3, 4):
            raise ValueError("threads 1–4")
        self.cache = CueCache(cache_bytes)
        torch.set_num_threads(threads)
        self.model = load_verified(path)
        # The packaged initializer selects its own thread count; restore the user budget.
        torch.set_num_threads(threads)

    def chunks(self, text, delivery, metrics=None):
        """Yield PCM16 mono after each sentence. Not frame-streaming inside the model."""
        import torch
        pace, pause = delivery.params()
        split = segments(text)
        total_bytes, started = 0, time.perf_counter()
        for i, chunk in enumerate(split):
            key = (chunk, pace)
            pcm = self.cache.get(key)
            cached = pcm is not None
            if pcm is None:
                with torch.inference_mode():
                    torch.manual_seed(42)
                    raw = self.model.apply_tts(ssml_text=mark_up(chunk, pace), speaker="baya",
                                               sample_rate=SAMPLE_RATE, put_accent=True, put_yo=True)
                    if raw.ndim != 1 or not 0 < raw.numel() <= 60 * SAMPLE_RATE:
                        raise ValueError("Unsupported duration or layout")
                    if not torch.isfinite(raw).all() or raw.abs().max().item() < .001:
                        raise ValueError("Invalid/silent synthesized segment")
                    pcm = (raw.clamp(-1, 1) * 32767).round().to(torch.int16).numpy().astype("<i2", copy=False).tobytes()
                self.cache.put(key, pcm)
            if len(split) > 1:
                pcm = joined_edges(pcm, i > 0, i < len(split) - 1)
            total_bytes += len(pcm) + (2 * SAMPLE_RATE * pause // 1000 if i else 0)
            if total_bytes > 64 << 20:
                raise ValueError("Synthesized output limit")
            if metrics is not None:
                metrics.append({"segment": i + 1, "sample_count": len(pcm)//2,
                                "pcm_ready_s": time.perf_counter() - started, "cue_cache_hit": cached})
            if i:
                yield bytes(2 * SAMPLE_RATE * pause // 1000)
            yield pcm


def write_wav(writer, chunks):
    with wave.open(writer, "wb") as w:
        w.setparams((1, 2, SAMPLE_RATE, 0, "NONE", "not compressed"))
        for pcm in chunks:
            w.writeframesraw(pcm)


def main(argv=None):
    p = argparse.ArgumentParser(description="Voice A (baya), private offline evaluation. No network or playback.")
    p.add_argument("--model", type=Path, required=True, help="exact local v5_6_ru.pt")
    p.add_argument("--style", choices=STYLES, default="neutral")
    p.add_argument("--pace", type=int, help="85–115 percent; independent of pitch")
    p.add_argument("--out", type=Path, required=True, help="new WAV, never overwritten")
    p.add_argument("--threads", type=int, choices=range(1, 5), default=1)
    args = p.parse_args(argv)
    # Text through stdin, not command line / process listing. No prompt in diagnostics.
    raw = sys.stdin.buffer.read(INPUT_LIMIT + 1)
    if len(raw) > INPUT_LIMIT:
        p.error("Text exceeds 8000 UTF-8 bytes")
    text = raw.decode("utf-8")
    delivery = Delivery(args.style, args.pace)
    delivery.params()
    segments(text)
    if args.out.exists():
        p.error("Output already exists")
    start = time.perf_counter()
    voice = VoiceA(args.model, args.threads)
    load = time.perf_counter() - start
    metrics = []
    # Aborted synthesis leaves no partial output. Link, never replace, on same volume.
    import os
    temp = tempfile.NamedTemporaryFile(prefix=".voice-a-", dir=args.out.parent, delete=False)
    try:
        with temp:
            write_wav(temp, voice.chunks(text, delivery, metrics))
        os.link(temp.name, args.out)
    finally:
        Path(temp.name).unlink(missing_ok=True)
    print(json.dumps({"profile": args.style, "model_sha256": MODEL_SHA, "load_s": load,
                      "segments": metrics, "pcm_payload_cache_bytes": voice.cache.size,
                      "audio_device_latency": "NOT_MEASURED"}))


if __name__ == "__main__":
    main()

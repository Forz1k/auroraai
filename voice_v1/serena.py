"""Opt-in local CustomVoice. No reference recording, no automatic downloads."""

import hashlib
import json
import os
import sys
import time
from pathlib import Path

import numpy as np

MODEL = "Qwen/Qwen3-TTS-12Hz-0.6B-CustomVoice"
REV = "85e237c12c027371202489a0ec509ded67b5e4b5"
FILES = json.loads(Path(__file__).with_name("serena_files.json").read_text())


def verify(folder):
    for name, digest in FILES.items():
        with (folder / name).open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != digest:
                raise ValueError("Unexpected Qwen file: " + name)
    if (
        {
            str(p.relative_to(folder).as_posix())
            for p in folder.rglob("*")
            if p.is_file()
        }
        - set(FILES)
        - {"README.md", ".gitattributes"}
    ):
        raise ValueError("Use a dedicated clean model folder")


def download(dest):
    import tempfile
    from urllib.request import urlopen

    dest = Path(dest)
    if dest.exists():
        raise FileExistsError(dest)
    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
        folder = Path(tmp) / "serena"
        (folder / "speech_tokenizer").mkdir(parents=True)
        for name in FILES:
            with (
                urlopen(
                    f"https://huggingface.co/{MODEL}/resolve/{REV}/{name}", timeout=120
                ) as src,
                (folder / name).open("xb") as f,
            ):
                while data := src.read(1 << 20):
                    if f.tell() > 1900 << 20:
                        raise ValueError("size")
                    f.write(data)
        verify(folder)
        folder.rename(dest)


class Serena:
    identity = "Serena · Qwen3-TTS 0.6B CustomVoice"
    sha = FILES["model.safetensors"]
    align = None

    def __init__(self, root, threads=1, precision="float32"):
        folder = Path(root) / "serena"
        verify(folder)
        os.environ["HF_HUB_OFFLINE"] = "1"
        import torch
        from qwen_tts import Qwen3TTSModel

        torch.set_num_threads(threads)
        self.model = Qwen3TTSModel.from_pretrained(
            str(folder),
            local_files_only=True,
            device_map="cpu",
            dtype={"float32": torch.float32, "bf16": torch.bfloat16}[precision],
            attn_implementation="eager",
            trust_remote_code=False,
        )
        if (
            "serena" not in self.model.get_supported_speakers()
            or "russian" not in self.model.get_supported_languages()
        ):
            raise ValueError("missing speaker/language")

    def render(self, p):
        import torch
        from scipy.signal import resample_poly

        with torch.inference_mode():
            torch.manual_seed(42)
            audio, rate = self.model.generate_custom_voice(
                text=p.text,
                language="Russian",
                speaker="Serena",
                non_streaming_mode=True,
                max_new_tokens=min(1000, max(128, len(p.text) * 4)),
            )
        x = np.asarray(audio[0], dtype=np.float32)
        if (
            rate != 24000
            or x.ndim != 1
            or not 2400 <= x.size <= rate * 60
            or not np.isfinite(x).all()
            or abs(x).max() < 0.001
        ):
            raise ValueError("Qwen output")
        y = resample_poly(x, 2, 1)
        return np.round(y * min(32767, 31000 / max(0.01, abs(y).max()))).astype(
            "<i2"
        ).tobytes(), dict(mode="custom_voice", words=[], focus=[], nativeRate=rate)


def probe(root, out, precision):
    import psutil
    from voice_a import write_wav

    from .audition import SAMPLE
    from .corpus import PROMPTS
    from .speech import Mood, Profile

    proc = psutil.Process()
    t = time.monotonic()
    q = Serena(root, 2, precision)
    print(
        json.dumps(
            dict(
                model=MODEL,
                rev=REV,
                precision=precision,
                seed=42,
                load=time.monotonic() - t,
                rss=proc.memory_info().rss,
            )
        ),
        flush=True,
    )
    out.mkdir(exist_ok=True, parents=True)
    for name, text in [
        ("meeting", PROMPTS[0][1]),
        ("danger", PROMPTS[10][1]),
        ("sample", SAMPLE),
        ("long", PROMPTS[2][2]),
    ]:
        chunks = []
        times = []
        for phrase in Mood().plan(text, Profile()):
            t = time.monotonic()
            pcm, meta = q.render(phrase)
            times.append(time.monotonic() - t)
            if chunks:
                chunks.append(bytes(96 * 90))
            chunks.append(pcm)
        seconds = sum(map(len, chunks)) / 96000
        write_wav(str(out / (name + ".wav")), chunks)
        print(
            json.dumps(
                dict(
                    name=name,
                    duration=seconds,
                    sec=times,
                    rtf=sum(times) / seconds,
                    rss=proc.memory_info().rss,
                ),
                ensure_ascii=False,
            ),
            flush=True,
        )


if __name__ == "__main__":
    if sys.argv[1] == "download":
        download(sys.argv[2])
    elif sys.argv[1] == "probe":
        probe(Path(sys.argv[2]), Path(sys.argv[3]), sys.argv[4])

"""One-time, opt-in downloads into a NEW trusted directory. No executable imports."""

import argparse, json
import hashlib
import shutil
import tarfile
import tempfile
import zipfile
from pathlib import Path
from urllib.request import urlopen

BASE = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/"
SOURCES = {
    "v5_6_ru.pt": (
        "https://models.silero.ai/models/tts/ru/",
        "04cc9b1d08ce38bcaa9d02c488d80d3e6806d17f7eaa7c95982f36a3cbf50b2e",
    ),
    "vosk-model-small-ru-0.22.zip": (
        "https://alphacephei.com/vosk/models/",
        "961d5ff98a17f4aa6de69864d0aa71fa5bac682301d2b5d17a3f24c5c99a46d4",
    ),
    "sherpa-onnx-nemo-ctc-giga-am-v3-russian-2025-12-16.tar.bz2": (
        BASE,
        "e1291d704460cab4a01716081170c86c12f6b15338a1534f71cc5956922adb52",
    ),
    "sherpa-onnx-zipformer-ru-int8-2025-04-20.tar.bz2": (
        BASE,
        "d6a651569aacc9a177259fa54705dd76acae23f6a4d62ea6797bd220d4b57163",
    ),
}


def unpack(path, root, digest):
    with path.open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != digest:
            raise ValueError("unexpected SHA256")
    if path.suffix == ".pt":
        shutil.copyfile(path, root / path.name)
    elif path.suffix == ".zip":
        with zipfile.ZipFile(path) as z:
            z.extractall(root)
    else:
        with tarfile.open(path) as tar:
            tar.extractall(
                root,
                members=[
                    m
                    for m in tar
                    if m.isfile()
                    and m.name.endswith((".txt", ".onnx", "LICENSE", "README.md"))
                ],
                filter="data",
            )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--private-evaluation", action="store_true", required=True)
    parser.add_argument("--models", type=Path, required=True)
    args = parser.parse_args()
    args.models.parent.mkdir(parents=True, exist_ok=True)
    if args.models.exists():
        raise FileExistsError("choose a new model directory")
    with tempfile.TemporaryDirectory(dir=args.models.parent) as tmp:
        root = Path(tmp) / "models"
        root.mkdir()
        for name, (base, digest) in SOURCES.items():
            dest = Path(tmp) / name
            print(name, flush=True)
            with urlopen(base + name, timeout=120) as source, dest.open("xb") as f:
                while data := source.read(1 << 20):
                    if f.tell() + len(data) > 180 << 20:
                        raise ValueError("oversized")
                    f.write(data)
            unpack(dest, root, digest)
        index = {}
        for path in root.rglob("*"):
            if path.is_file():
                with path.open("rb") as f:
                    index[path.relative_to(root).as_posix()] = hashlib.file_digest(
                        f, "sha256"
                    ).hexdigest()
        (root / "integrity.json").write_text(json.dumps(index), encoding="utf8")
        root.rename(args.models)


if __name__ == "__main__":
    main()

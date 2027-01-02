"""Portable Windows entry point. All dependencies stay inside this directory."""

from pathlib import Path
import json, platform, time, hashlib, sys, subprocess, tempfile, zipfile, os
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[1]
MODEL = ROOT / "voice-models"
PY = sys.executable
LLAMA = "https://github.com/ggml-org/llama.cpp/releases/download/b8400/llama-b8400-bin-win-cpu-x64.zip"
BIN_HASH = "52147e47694608f7641dfac9b9fdfb34468107e641e8dffaa35424c1118116cd"


def checked(url, dest, digest, maximum):
    if dest.is_file():
        with dest.open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() == digest:
                return
    sha = hashlib.sha256()
    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
        partial = Path(tmp) / "download"
        with urlopen(url, timeout=120) as r, partial.open("xb") as f:
            while data := r.read(1048576):
                if f.tell() + len(data) > maximum:
                    raise ValueError("size")
                sha.update(data)
                f.write(data)
        if sha.hexdigest() != digest:
            raise ValueError("SHA256 mismatch")
        partial.replace(dest)


def execute(*args):
    subprocess.run([PY, *map(str, args)], check=True, cwd=ROOT)


def pip(*args):
    execute(
        "-m",
        "pip",
        "--isolated",
        "install",
        "--disable-pip-version-check",
        "--no-cache-dir",
        *args,
    )


def tiny():
    from .tiny import URL, FILES

    path = MODEL / "tiny/onnx"
    path.mkdir(exist_ok=True, parents=True)
    pip("--no-deps", "tiny-voca-ru==0.2.3")
    for n, h in FILES.items():
        checked(URL + n, path / n, h, 30 << 20)
    from .tiny import Tiny

    Tiny(MODEL)
    (MODEL / "tiny/.ok").touch()


def llm():
    from .chat_host import MODEL_SHA, MODEL_URL

    checked(MODEL_URL, MODEL / "dialogue.gguf", MODEL_SHA, 510000000)
    if not (MODEL / "llama").is_dir():
        with tempfile.TemporaryDirectory(dir=MODEL) as tmp:
            archive = Path(tmp) / "llama.zip"
            checked(LLAMA, archive, BIN_HASH, 300 << 20)
            child = Path(tmp) / "bin"
            with zipfile.ZipFile(archive) as z:
                z.extractall(child)
            if not list(child.rglob("llama-server.exe")):
                raise ValueError("executable")
            (child / "integrity.json").write_text(
                json.dumps(inventory(child)), encoding="utf8"
            )
            child.rename(MODEL / "llama")
    if not valid(MODEL / "llama"):
        raise RuntimeError("llama integrity")


def prepare():
    stamp = ROOT / "runtime/.installed"
    if not stamp.exists():
        pip("torch==2.8.0+cpu", "--index-url", "https://download.pytorch.org/whl/cpu")
        pip("-r", "voice_v1/requirements.txt")
        execute("-m", "pip", "check")
        execute(
            "-c",
            "import torch, numpy, scipy, parselmouth, sherpa_onnx, vosk, onnxruntime, aiohttp; print(torch.__version__, torch.backends.cpu.get_cpu_capability())",
        )
        stamp.touch()
    if not MODEL.exists():
        execute(
            "-m", "voice_v1.setup_models", "--models", MODEL, "--private-evaluation"
        )


def verify():
    bad = []
    for line in (ROOT / "SHA256SUMS").read_text(encoding="utf8").splitlines():
        digest, name = line.split("  ", 1)
        p = ROOT / name
        if not p.is_file() or hashlib.sha256(p.read_bytes()).hexdigest() != digest:
            bad.append(name)
    if bad:
        raise RuntimeError("Re-extract original archive: " + str(bad[:3]))


def inventory(root):
    data = {}
    for p in root.rglob("*"):
        if p.is_file() and p.name != "integrity.json":
            with p.open("rb") as f:
                data[p.relative_to(root).as_posix()] = hashlib.file_digest(
                    f, "sha256"
                ).hexdigest()
    return data


def valid(root):
    try:
        digest = json.loads((root / "integrity.json").read_text(encoding="utf8"))
        if root == MODEL:
            if not digest or not all(
                any(k.startswith(prefix) for k in digest)
                for prefix in [
                    "v5_6_ru.pt",
                    "vosk-",
                    "sherpa-onnx-nemo",
                    "sherpa-onnx-zipformer",
                ]
            ):
                return False
            for name, sha in digest.items():
                p = (root / name).resolve()
                if not p.is_relative_to(root.resolve()):
                    return False
                with p.open("rb") as f:
                    if hashlib.file_digest(f, "sha256").hexdigest() != sha:
                        return False
            return True
        return bool(digest) and inventory(root) == digest
    except (OSError, ValueError, TypeError, AttributeError):
        return False


def dialogue_ok():
    from .chat_host import MODEL_SHA

    try:
        with (MODEL / "dialogue.gguf").open("rb") as f:
            return hashlib.file_digest(f, "sha256").hexdigest() == MODEL_SHA
    except OSError:
        return False


def diagnostics():
    data = dict(
        os=platform.system(),
        version=platform.release(),
        python=platform.python_version(),
        models=valid(MODEL),
        dialogueVerified=dialogue_ok(),
        tinyInstalled=(MODEL / "tiny/.ok").exists(),
        llamaVerified=valid(MODEL / "llama"),
        sdk=False,
    )
    try:
        execute("-m", "pip", "check")
        if not data["models"]:
            raise RuntimeError("models")
        check_sdk()
        data["sdk"] = True
    finally:
        (ROOT / "diagnostics.json").write_text(
            json.dumps(data, indent=2), encoding="utf8"
        )
        print("Отчёт сохранён в diagnostics.json")


def check_sdk():
    from .local import MODELS
    from voice_a import MODEL_SHA

    with (MODEL / "v5_6_ru.pt").open("rb") as f:
        assert hashlib.file_digest(f, "sha256").hexdigest() == MODEL_SHA
    for name, p in MODELS.items():
        print(name, (MODEL / p).is_dir())
    execute("-m", "voice_v1.runtime_check", MODEL)


def studio(chat=False, trial=False):
    opts = ["-m", "voice_v1.server", "--models", MODEL, "--warm-cues", "--open"]
    if (MODEL / "tiny/.ok").is_file():
        opts.append("--tiny")
    if chat:
        if not valid(MODEL / "llama"):
            raise RuntimeError("llama integrity")
        opts += ["--local-chat", next((MODEL / "llama").rglob("llama-server.exe"))]
    if trial:
        opts += ["--self-check"]
    execute(*opts)


def main():
    os.chdir(ROOT)
    verify()
    if sys.argv[1:] == ["--ci-restart"]:
        diagnostics()
        studio(True, True)
        return
    if sys.argv[1:] == ["--ci-private-evaluation"]:
        prepare()
        tiny()
        llm()
        diagnostics()
        studio(True, True)
        return
    if not (ROOT / "runtime/.installed").exists() or not MODEL.exists():
        print("Первый запуск. Нужен интернет и около 4 ГБ свободного места.")
        print("Будут скачаны CPU-библиотеки и модели, включая Silero CC BY-NC 4.0.")
        if input("Для личной некоммерческой проверки введите YES > ").strip() != "YES":
            return
        prepare()
    if not valid(MODEL) or ((MODEL / "llama").exists() and not valid(MODEL / "llama")):
        print(
            "Нарушена целостность моделей. Старую папку сохраним рядом. Нужен интернет."
        )
        if (
            input("Повторить установку для личного некоммерческого теста? YES > ")
            != "YES"
        ):
            return
        MODEL.rename(ROOT / ("backup-" + str(time.time_ns())))
        prepare()
    print("1  Студия · локальные команды и настройка API")
    print("2  Студия · локальный диалог с Qwen 0.5B")
    print("3  Диагностика SDK без микрофона")
    print("4  Добавить экспериментальный голос Tiny Voca RU")
    print("0  Выход")
    choice = input("Режим [1] > ").strip() or "1"
    if choice == "3":
        diagnostics()
    if choice == "4":
        if input("Загрузить Tiny Voca RU и зависимости? YES > ") == "YES":
            tiny()
    if choice == "2" and (not (MODEL / "llama").exists() or not dialogue_ok()):
        if (
            input("Загрузить llama.cpp и Qwen2.5 0.5B Q4 (около 550 МБ)? YES > ")
            != "YES"
        ):
            return
        llm()
    if choice in ("1", "2"):
        print("Для завершения нажмите Ctrl+C в этом окне.")
        studio(choice == "2")


if __name__ == "__main__":
    try:
        main()
    except Exception as e:
        print(
            "Ошибка",
            type(e).__name__,
            "Проверьте сеть и место. Повторите запуск Aurora.cmd. Для проверки выберите 3.",
        )
        sys.exit(1)
    except KeyboardInterrupt:
        pass

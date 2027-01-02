"""Optional owned llama.cpp child process. No discovery, uploads or keys in command lines."""

from pathlib import Path
import tempfile, secrets, subprocess, hashlib, os, time, json
from urllib.request import build_opener, ProxyHandler, Request
from urllib.error import URLError

MODEL_SHA = "74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db"
MODEL_URL = "https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/9217f5db79a29953eb74d5343926648285ec7e67/qwen2.5-0.5b-instruct-q4_k_m.gguf"


class ChatHost:
    def __init__(self, root, exe):
        model = (Path(root) / "dialogue.gguf").resolve()
        with model.open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != MODEL_SHA:
                raise ValueError("GGUF mismatch")
        self.url = "http://127.0.0.1:48770"
        self.key = secrets.token_urlsafe(32)
        exe = Path(exe).resolve(strict=True)
        self.child = None
        with tempfile.TemporaryDirectory() as d:
            k = Path(d) / "key"
            k.write_text(self.key, encoding="ascii")
            env = {**os.environ, "LD_LIBRARY_PATH": str(exe.parent)}
            self.child = subprocess.Popen(
                [
                    str(exe),
                    "-m",
                    str(model),
                    "-c",
                    "2048",
                    "-t",
                    "1",
                    "-tb",
                    "1",
                    "-np",
                    "1",
                    "-ngl",
                    "0",
                    "--host",
                    "127.0.0.1",
                    "--port",
                    "48770",
                    "--no-webui",
                    "--api-key-file",
                    str(k),
                    "--log-disable",
                ],
                cwd=exe.parent,
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            try:
                http = build_opener(ProxyHandler({}))
                for _ in range(200):
                    if self.child.poll() is not None:
                        raise RuntimeError("local model did not start")
                    try:
                        with http.open(self.url + "/health", timeout=0.5) as r:
                            if json.load(r)["status"] == "ok":
                                time.sleep(0.15)
                                self.warm(http)
                                return
                    except (URLError, TimeoutError):
                        pass
                    time.sleep(0.15)
                raise TimeoutError("local model")
            except BaseException:
                self.close()
                raise

    def warm(self, http):
        # Prime the common system prefix locally, without user content.
        from .conversation import SYSTEM

        url, key = self.endpoint()
        data = json.dumps(
            dict(
                model="aurora-local",
                messages=[
                    dict(role="system", content=SYSTEM),
                    dict(role="user", content="Привет."),
                ],
                cache_prompt=True,
                max_tokens=1,
            )
        ).encode()
        with http.open(
            Request(
                url,
                data,
                {"Authorization": "Bearer " + key, "Content-Type": "application/json"},
            ),
            timeout=30,
        ) as r:
            if not json.load(r).get("choices"):
                raise RuntimeError("local warmup")

    def endpoint(self):
        if self.child.poll() is not None:
            raise RuntimeError("local model stopped")
        return self.url + "/v1/chat/completions", self.key

    def close(self):
        if self.child and self.child.poll() is None:
            self.child.terminate()
            try:
                self.child.wait(5)
            except subprocess.TimeoutExpired:
                self.child.kill()
                self.child.wait()

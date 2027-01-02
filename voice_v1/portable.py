"""Identical unpacked payload on the builder and Windows CI. No bundled model weights."""

import sys, subprocess, hashlib, zipfile, io
from pathlib import Path
from urllib.request import urlopen

URL = "https://api.nuget.org/v3-flatcontainer/python/3.12.10/python.3.12.10.nupkg"
DIGEST = "0eb85c2dfccccf1b17352de4c397f69194035b7d37149eacc16f1147d93de3b8"


def build(dest, nuget=None):
    raw = Path(nuget).read_bytes() if nuget else urlopen(URL, timeout=90).read()
    assert hashlib.sha256(raw).hexdigest() == DIGEST
    with zipfile.ZipFile(io.BytesIO(raw)) as z:
        files = {
            "runtime/" + n[6:]: z.read(n)
            for n in z.namelist()
            if n.startswith("tools/") and not n.endswith("/")
        }
    assert "runtime/python.exe" in files and "runtime/LICENSE.txt" in files

    def git(*args):
        return subprocess.check_output(["git", *args])

    files["REVISION.txt"] = git("rev-parse", "HEAD").strip() + b"\n"
    paths = ["Aurora.cmd", "crates/aurora-voice/src/pronounce-ru.tsv"]
    paths += [
        "scripts/" + s + ".py"
        for s in ["voice_a", "voice_prosody_worker", "context_focus_v2", "prosody_plan"]
    ]
    paths += [
        "voice_v1/" + s + ".py"
        for s in "__init__ desktop server local session conversation tiny chat_host echo gaming game_client nexora_client bridge listen sdk serena routing speech mirror setup_models soak runtime_check self_check".split()
    ]
    paths += [
        "voice_v1/" + n
        for n in [
            "studio.html",
            "requirements.txt",
            "serena_files.json",
            "API.md",
            "V11.md",
            "V12.md",
            "V13.md",
            "LICENSES12.md",
        ]
    ]
    for path in paths:
        files[path] = git("show", "HEAD:" + path)
    files["START_HERE.md"] = files["voice_v1/V13.md"]
    files["SHA256SUMS"] = "".join(
        hashlib.sha256(raw).hexdigest() + "  " + name + "\n"
        for name, raw in sorted(files.items())
    ).encode()
    # Stored entries make the outer hash independent of platform zlib versions.
    with zipfile.ZipFile(dest, "w") as archive:
        for name, value in sorted(files.items()):
            info = zipfile.ZipInfo(name)
            info.create_system = 0
            info.external_attr = 32
            archive.writestr(info, value)
    print("Portable SHA256", hashlib.sha256(Path(dest).read_bytes()).hexdigest())


if __name__ == "__main__":
    build(*sys.argv[1:])

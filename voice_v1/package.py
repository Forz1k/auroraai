"""Pack only committed sources and explicitly selected, checked QA artifacts."""

import hashlib
import io
import json
import subprocess
import sys
import wave
import zipfile
from pathlib import Path


def git(*args):
    return subprocess.check_output(["git", *args])


def write_zip(path, files):
    hashes = "".join(
        hashlib.sha256(data).hexdigest() + "  " + name + "\n"
        for name, data in sorted(files.items())
    )
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED, compresslevel=5) as z:
        for name, data in sorted(files.items()):
            z.writestr(name, data)
        z.writestr("SHA256SUMS", hashes)
    with zipfile.ZipFile(path) as z:
        assert z.testzip() is None
        for line in z.read("SHA256SUMS").decode().splitlines():
            sha, name = line.split("  ", 1)
            assert sha == hashlib.sha256(z.read(name)).hexdigest()
    print(path, len(files) + 1, path.stat().st_size)


def recordings(root, manifest, n):
    rows = json.loads(Path("voice_v1/evidence", manifest).read_text(encoding="utf-8"))
    assert len(rows) == n
    out = {}
    for name, row in rows.items():
        assert Path(name).name == name and name.endswith(".wav")
        data = (root / name).read_bytes()
        with wave.open(io.BytesIO(data)) as w:
            assert (w.getframerate(), w.getnchannels(), w.getsampwidth()) == (
                48000,
                1,
                2,
            )
            assert (
                hashlib.sha256(w.readframes(w.getnframes())).hexdigest()
                == row["pcmSha256"]
            )
        out[name] = data
    return out


def main(audio, review, dest):
    dest.mkdir(exist_ok=True, parents=True)
    blind = recordings(review, "blind-audio.json", 10)
    for name in ("START.html", "ПРОЧТИ.txt"):
        blind[name] = (review / name).read_bytes()
    assert all(n.encode() in blind["START.html"] for n in blind if n.endswith(".wav"))
    write_zip(dest / "AURORA_VOICE_B4_ARTISTIC_AB_REVIEW.zip", blind)
    with zipfile.ZipFile(io.BytesIO(git("archive", "--format=zip", "HEAD"))) as z:
        files = {n: z.read(n) for n in z.namelist() if not n.endswith("/")}
    files["START_HERE.md"] = files["voice_v1/README.md"]
    files["REVISION.txt"] = git("rev-parse", "HEAD")
    files["CHANGELOG.md"] = files["voice_v1/AUDIT.md"]
    files.update({"Review/" + n: b for n, b in blind.items()})
    files.update(
        {"Audio/" + n: b for n, b in recordings(audio, "acoustic.json", 36).items()}
    )
    for n in ("variants.json", "audition.json"):
        files["Audio/" + n] = (audio / n).read_bytes()
    write_zip(dest / "AURORA_VOICE_ENGINE_V1_NATURAL_SPEECH_QA.zip", files)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))

"""Verify the real compiler engine banner from the pinned Inno 6.7.1 invocation."""
from pathlib import Path
import sys

VERSION = "6.7.1"
PREFIX = b"Compiler engine version:"
BANNER = PREFIX + b" Inno Setup " + VERSION.encode("ascii")
MAX_LOG = 8 * 1024 * 1024


def engine_version(log):
    if len(log) > MAX_LOG:
        raise ValueError("Compiler receipt exceeds bound")
    # Reject conflicting declarations, malformed versions, and non-release suffixes.
    lines = [line for line in log.splitlines() if line.strip().lower().startswith(PREFIX.lower())]
    if lines != [BANNER]:
        raise ValueError("Compiler engine banner missing, unexpected or ambiguous")
    return VERSION


if __name__ == "__main__":
    with Path(sys.argv[1]).open("rb") as stream:
        print(engine_version(stream.read(MAX_LOG + 1)))

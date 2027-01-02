"""Private Aurora Voice SDK v1, running alongside the existing desktop worker."""

import sys
from pathlib import Path

# Reuse the repository's existing voice implementation and checked lexicon.
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
VERSION = "1.3-qa"

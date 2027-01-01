"""Model benchmark, no speakers. Run in its own Python process."""

import time

start = time.perf_counter()
import hashlib
import json
import platform
import sys

import numpy as np
import psutil

from .corpus import PROMPTS
from .local import Baya
from .speech import Mood, Profile, normalize


def stats(x):
    return {f"p{p}": float(np.percentile(x, p)) for p in (50, 95, 99)}


def main():
    root, seconds = sys.argv[1:3]
    proc = psutil.Process()
    t = time.perf_counter()
    model = Baya(root)
    report = dict(
        platform=platform.platform(),
        loadSec=time.perf_counter() - t,
        threads=2,
        sha=model.sha,
    )
    profile = Profile()
    mood = Mood()

    def one(i):
        t = time.perf_counter()
        plan = next(mood.plan(normalize(PROMPTS[i % 12][1]), profile))
        pcm, info = model.render(plan)
        dt = time.perf_counter() - t
        return [
            i % 12,
            dt,
            len(pcm) / 96000,
            proc.memory_info().rss,
            hashlib.sha256(pcm).hexdigest(),
        ]

    report["cold"] = one(0)
    report["startupToFirstSec"] = time.perf_counter() - start
    rows = []
    t = time.perf_counter()
    proc.cpu_percent()
    while time.perf_counter() - t < float(seconds) or len(rows) < 50:
        rows.append(one(len(rows)))
        time.sleep(0.12)
    total = time.perf_counter() - t
    peak = max(r[3] for r in rows)
    report.update(
        duration=total,
        n=len(rows),
        rssPeakSampled=peak,
        processCPUPercent=proc.cpu_percent(),
        warmTTFAsec=stats([r[1] for r in rows]),
        rtf=stats([r[1] / r[2] for r in rows]),
        rtfAggregate=sum(r[1] for r in rows) / sum(r[2] for r in rows),
        columns=["prompt", "sec", "audioSec", "rssBytes", "sha256pcm"],
        rows=rows,
    )
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()

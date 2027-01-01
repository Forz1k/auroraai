"""Measure request admission, native synthesis, transport encoding and CPU contention separately."""

import base64
import json
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
import psutil

from . import VERSION
from .corpus import PROMPTS
from .local import Baya, Decoder, downsample
from .speech import Mood, Profile, normalize

now = time.perf_counter


def counters():
    p = Path("/sys/fs/cgroup/cpu.stat")
    return (
        {k: int(v) for k, v in (line.split() for line in p.read_text().splitlines())}
        if p.exists()
        else {}
    )


def pct(values):
    return [round(float(x), 3) for x in np.percentile(values, [50, 95, 99])]


def bench(root, threads, load, n, asr_threads):
    proc = psutil.Process()
    t = now()
    tts = Baya(root, threads)
    init = now() - t

    def call(i, submit):
        start = now()
        plan = next(Mood().plan(normalize(PROMPTS[i % 12][1]), Profile()))
        begin = now()
        pcm, _ = tts.render(plan)
        first = now()
        for j in range(0, len(pcm), 9600):
            json.dumps({"data": base64.b64encode(pcm[j : j + 9600]).decode()})
        return [
            (start - submit) * 1000,
            (begin - start) * 1000,
            (first - begin) * 1000,
            (first - submit) * 1000,
            (now() - first) * 1000,
            len(pcm) / 96000,
        ], pcm

    stop = threading.Event()
    entered = threading.Event()
    stt = []
    with ThreadPoolExecutor(1) as pool:
        cold, pcm = pool.submit(call, 0, now()).result()
        utterance = downsample(pcm)
        for i in range(1, 12):
            pool.submit(call, i, now()).result()
        if load != "idle":
            engine = (
                Decoder(root, "giga", threads=asr_threads)
                if asr_threads
                else Decoder(root, "giga")
            )
            engine.decode(utterance)

            def background():
                while not stop.is_set():
                    t = now()
                    entered.set()
                    engine.decode(utterance)
                    stt.append(now() - t)
                    if load == "realtime":
                        stop.wait(max(0, len(utterance) / 32000 - stt[-1]))

            worker = threading.Thread(target=background)
            worker.start()
            assert entered.wait(10)
        before = counters()
        cpu = proc.cpu_times()
        switches = proc.num_ctx_switches()
        start = now()
        rows = []
        try:
            for i in range(n):
                rows.append(pool.submit(call, i, now()).result()[0])
                time.sleep(0.12)
        finally:
            stop.set()
            if load != "idle":
                worker.join()
        after = counters()
        duration = now() - start
        cpu2 = proc.cpu_times()
    data = np.array(rows)
    print(
        json.dumps(
            dict(
                version=VERSION,
                threads=threads,
                asrThreads=asr_threads or 2,
                load=load,
                loadSec=init,
                cold=cold[3],
                n=n,
                duration=duration,
                quantiles=[50, 95, 99],
                cpuPercent=100
                * (cpu2.user + cpu2.system - cpu.user - cpu.system)
                / duration,
                cgroup={k: v - before[k] for k, v in after.items()},
                mainSwitches=[b - a for a, b in zip(switches, proc.num_ctx_switches())],
                rss=proc.memory_info().rss,
                asrSec=stt,
                ms={
                    k: pct(data[:, i])
                    for i, k in enumerate(
                        ["schedule", "plan", "render", "first", "encode"]
                    )
                },
                rtf=data[:, 3].sum() / 1000 / data[:, 5].sum(),
                rows=rows,
            )
        ),
        flush=True,
    )


if __name__ == "__main__":
    root, threads, asr, n = sys.argv[1:]
    for load in ("idle", "realtime", "saturated"):
        bench(Path(root), int(threads), load, int(n), int(asr))

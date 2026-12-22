"""Fresh reproducible private listening set and raw cloud metrics; no microphone."""
from __future__ import annotations

import argparse
import hashlib
import json
import platform
import sys
import time
from pathlib import Path
import psutil
from voice_a import Delivery, MODEL_SHA, SAMPLE_RATE, STYLES, VoiceA, segments, spoken_text, write_wav

PHRASES = {
    "01_greeting": "Привет! Я Аврора. С чего начнём?",
    "02_technical": "Открыть Visual Studio Code? Или сначала запустить cargo test?",
    "03_help": "Не спеши. Давай проверим всё по порядку.",
}

def process_stats(proc):
    m = proc.memory_info()
    cpu = proc.cpu_times()
    high = getattr(m, "peak_wset", None)
    if high is None and sys.platform == "linux":
        line = next(l for l in Path("/proc/self/status").read_text().splitlines() if l.startswith("VmHWM:"))
        high = int(line.split()[1]) * 1024
    return {"rss_bytes": m.rss, "process_high_water_bytes": high,
            "process_cpu_s": cpu.system + cpu.user}

def main(argv=None):
    p = argparse.ArgumentParser()
    p.add_argument("--model", type=Path, required=True)
    p.add_argument("--output", type=Path, required=True)
    args = p.parse_args(argv)
    args.output.mkdir(exist_ok=False)
    proc = psutil.Process()
    start = time.perf_counter()
    a = VoiceA(args.model)
    import torch
    env = {"torch": torch.__version__, "platform": platform.platform(),
           "python": platform.python_version(), "torch_threads": torch.get_num_threads(),
           "sample_rate": SAMPLE_RATE, "model_sha256": MODEL_SHA,
           "load_import_verify_s": time.perf_counter() - start, "after_load":process_stats(proc),
           "scope": "cloud Linux CPU; exclusive memory attribution, playback latency, VRAM and listener rating NOT_MEASURED"}
    rows = []
    def record(text, profile, cue, file=None):
        stats, before = [], process_stats(proc)
        started = time.perf_counter()
        if file:
            with file.open("xb") as w:
                write_wav(w, a.chunks(text, Delivery(profile), stats))
        else:
            for _ in a.chunks(text, Delivery(profile), stats): pass
        elapsed = time.perf_counter() - started
        after = process_stats(proc)
        data = {"style":profile, "cue":cue,"segments":stats,"wall_s":elapsed,
                "cpu_delta_s":after["process_cpu_s"]-before["process_cpu_s"],"after":after,
                "audio_cache_payload_bytes":a.cache.size}
        if file:
            import wave
            with wave.open(str(file), "rb") as w:
                data["duration_s"] = w.getnframes()/w.getframerate()
            data["sha256"] = hashlib.sha256(file.read_bytes()).hexdigest()
        rows.append(data)
    for k in range(6):
        record("Слушаю.", "neutral", f"cache_public_{k}")
    # Deliberately not cached. Warm-up done, order rotated per phrase.
    for i, (name,text) in enumerate(PHRASES.items()):
        styles = list(STYLES)
        for profile in styles[i:] + styles[:i]:
            record(text, profile, name, args.output/f"{name}_{profile}.wav")
    # Direct V2 synthesis path on the same display/spoken words, speaker, 48 kHz
    # and shared unit gain. These are fresh controls, not historical V2 timings.
    for name, text in PHRASES.items():
        started = time.perf_counter()
        before = process_stats(proc)
        with torch.inference_mode():
            torch.manual_seed(42)
            wave_tensor = a.model.apply_tts(text=spoken_text(text), speaker="baya", sample_rate=SAMPLE_RATE)
            if not torch.isfinite(wave_tensor).all() or wave_tensor.abs().max().item() < .001:
                raise ValueError("Invalid control audio")
            pcm = (wave_tensor.clamp(-1, 1)*32767).round().to(torch.int16).numpy().astype("<i2", copy=False).tobytes()
        file = args.output/f"{name}_control.wav"
        with file.open("xb") as w: write_wav(w, [pcm])
        after = process_stats(proc)
        rows.append({"style":"control", "cue":name, "duration_s":len(pcm)/(2*SAMPLE_RATE),
                     "wall_s": time.perf_counter()-started, "cpu_delta_s":after["process_cpu_s"]-before["process_cpu_s"],
                     "after":after, "sha256":hashlib.sha256(file.read_bytes()).hexdigest()})
    (args.output/"measurements.json").write_text(json.dumps({"environment":env, "rows":rows}, indent=2),encoding="utf-8")
    (args.output/"texts.json").write_text(json.dumps({k:{"display":v,"spoken":segments(v)}
        for k,v in PHRASES.items()}, ensure_ascii=False,indent=2),encoding="utf-8")
    print(f"{len(PHRASES) * (1 + len(STYLES))} fresh WAVs; {len(rows)} raw runs")

if __name__ == "__main__":
    main()

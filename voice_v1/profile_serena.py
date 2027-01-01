"""Non-destructive CPU investigation. Timers overlap by design."""

from pathlib import Path
import sys, json, time, collections
import psutil
from .serena import Serena
from .speech import Profile, Mood
from .local import Decoder, downsample, Baya
from voice_a import write_wav

now = time.perf_counter


def run(root, mode, out):
    import torch

    start = now()
    stats = collections.Counter()

    def measure(obj, method, label):
        original = getattr(obj, method)

        def timed(*args, **kw):
            t = now()
            y = original(*args, **kw)
            stats[label] += now() - t
            stats[label + "Calls"] += 1
            return y

        setattr(obj, method, timed)

    if mode == "tiny":
        from .tiny import Tiny

        provider = Tiny(root)
    elif mode == "baya":
        provider = Baya(root, 1)
    else:
        provider = Serena(root, 2, "float32" if mode in ("fp32", "int8") else "bf16")
        model = provider.model.model
        if mode == "int8":
            # Keep codec, embeddings and heads floating point.
            for block in (model.talker.model, model.talker.code_predictor.model):
                torch.ao.quantization.quantize_dynamic(
                    block, {torch.nn.Linear}, dtype=torch.qint8, inplace=True
                )
        measure(model.talker, "generate", "talker")
        measure(model.talker.code_predictor, "generate", "predictor")
        measure(model.speech_tokenizer, "decode", "codec")
    proc = psutil.Process()
    out.mkdir(exist_ok=True)
    print(
        json.dumps(dict(mode=mode, load=now() - start, rss=proc.memory_info().rss)),
        flush=True,
    )
    for i, text in enumerate(("Илья, привет!", "Как у тебя сегодня дела?")):
        stats.clear()
        t = now()
        pcm, _ = provider.render(
            next(Mood().plan(text, Profile(adaptive=False, pace=100)))
        )
        wall = now() - t
        write_wav(str(out / f"{mode}-{i}.wav"), [pcm])
        print(
            json.dumps(
                dict(
                    mode=mode,
                    text=text,
                    elapsed=wall,
                    duration=len(pcm) / 96000,
                    rtf=wall * 96000 / len(pcm),
                    rss=proc.memory_info().rss,
                    **stats,
                ),
                ensure_ascii=False,
            ),
            flush=True,
        )


if __name__ == "__main__":
    run(Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3]))

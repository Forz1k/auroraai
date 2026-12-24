"""Run once per profile in a new interpreter for independent process peaks."""
import sys, time, wave, json, hashlib
from pathlib import Path
import psutil, torch, numpy as np
from voice_phrases import prompts
from voice_pool import measure,seed
from time import perf_counter as now

model_path, character, output = sys.argv[1:]
model_path, output=Path(model_path),Path(output)
output.mkdir(exist_ok=True,parents=True)
digest=hashlib.sha256(model_path.read_bytes()).hexdigest()
expected="896ab96347d5bd781ab97959d4fd6885620e5aab52405d3445626eb7c1414b00" if character.split(",")[0].isdigit() else "04cc9b1d08ce38bcaa9d02c488d80d3e6806d17f7eaa7c95982f36a3cbf50b2e"
if digest!=expected:
    raise ValueError("Check Silero model version and SHA256")
torch.set_num_threads(3)
process=psutil.Process()
start=now()
model=torch.package.PackageImporter(str(model_path)).load_pickle("tts_models","model")
load=now()-start
for character in sys.argv[2].split(','):
    output=Path('target/tts-assets')/character
    output.mkdir(exist_ok=True)
    kwargs=dict(speaker=character)
    if character.isdigit():
        kwargs=dict(speaker="random",voice_path=f"target/tts-assets/pool/{character}.pt")
    rows=[]
    with torch.inference_mode():
        for i,text in enumerate(prompts,1):
            seed(42)
            start=now()
            cpu=time.process_time()
            x=model.apply_tts(text=text,sample_rate=48000,**kwargs).numpy()
            elapsed=now()-start
            row=dict(profile=character,phrase=i,seconds=elapsed,cpu=time.process_time()-cpu,peak_mib=process.memory_info().peak_wset/2**20,load=load,duration=len(x)/48000,bytes=model_path.stat().st_size,sha256=digest)
            if not len(x) or not np.isfinite(x).all() or np.max(np.abs(x))<0.01:
                raise ValueError("Invalid waveform")
            row["f0"]=int(measure(x)[1])
            row["dbfs"]=round(20*np.log10(float(np.std(x))),2)
            row["rtf"]=elapsed/row["duration"]
            rows.append(row)
            print(i,character,row["f0"],round(elapsed,2),flush=True)
            with wave.open(str(output/f"{i:02}.wav"),"wb") as w:
                w.setparams((1,2,48000,0,"NONE",""))
                w.writeframes((np.clip(x,-1,1)*32767).astype('<i2').tobytes())
    (output/"results.json").write_text(json.dumps(rows,indent=2))

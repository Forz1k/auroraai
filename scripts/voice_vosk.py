"""Run separately with Vosk TTS 0.3.61 and unpacked 0.7 multi."""
from pathlib import Path
import psutil, time, sys, json, hashlib, wave
import numpy as np
from vosk_tts import Model,Synth
from voice_phrases import prompts

root=Path("target/tts-assets")
path=root/"vosk-model-tts-ru-0.7-multi"
process=psutil.Process()
start=time.perf_counter()
model=Model(model_path=str(path))
synth=Synth(model)
load=time.perf_counter()-start
digest=hashlib.sha256((root/"multi.zip").read_bytes()).hexdigest()
size=sum(f.stat().st_size for f in path.iterdir())
for speaker in range(3):
    output=root/f"vosk{speaker}"
    output.mkdir(exist_ok=True)
    rows=[]
    for i,text in enumerate(prompts,1):
        start=time.perf_counter()
        cpu=time.process_time()
        x=synth.synth_audio(text.replace("—",","),speaker_id=speaker)
        elapsed=time.perf_counter()-start
        row=dict(profile=output.name,phrase=i,seconds=elapsed,cpu=time.process_time()-cpu,peak_mib=process.memory_info().peak_wset/2**20,load=load,duration=len(x)/22050,bytes=size,sha256=digest)
        if x.dtype!=np.int16 or not len(x) or np.max(np.abs(x))<300:
            raise ValueError(f"Bad signal {x.dtype} {x.shape}")
        row["f0"]=None
        row["dbfs"]=round(20*np.log10(float(np.std(x))/32768),2)
        row["rtf"]=elapsed/row["duration"]
        rows.append(row)
        print(i,output.name,round(elapsed,2),flush=True)
        with wave.open(str(output/f"{i:02}.wav"),"wb") as w:
            w.setparams((1,2,22050,0,"NONE",""))
            w.writeframes(x.tobytes())
    (output/"results.json").write_text(json.dumps(rows,indent=2))

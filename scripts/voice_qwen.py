"""Offline Qwen3 VoiceDesign measurement on the same research prompts."""
import os, sys, time, wave, json
from pathlib import Path
os.environ["HF_HUB_OFFLINE"]="1"
from time import perf_counter as now
import psutil, torch, numpy as np
from qwen_tts import Qwen3TTSModel
from voice_phrases import prompts

directory, dest=map(Path,sys.argv[1:3])
dest.mkdir(exist_ok=True,parents=True)
torch.set_num_threads(6)
process=psutil.Process()
start=now()
model=Qwen3TTSModel.from_pretrained(str(directory),local_files_only=True,device_map="cpu",dtype=torch.float32,attn_implementation="eager")
load=now()-start
print("load",load,flush=True)
style="Adult female, native standard Russian. Warm low mezzo voice, relaxed confidence and a slight smile. Keep diction crisp. Smooth expressive, measured delivery, subtle emphasis on key words. Conversational, not theatrical."
for i,text in enumerate(prompts,1):
    torch.manual_seed(31)
    start=now()
    cpu=time.process_time()
    waves,rate=model.generate_voice_design(text=text,language="Russian",instruct=style,max_new_tokens=max(140,len(text)*3))
    elapsed=now()-start
    stats=dict(seconds=elapsed,cpu=time.process_time()-cpu,peak_mib=process.memory_info().peak_wset/2**20,load=load,duration=len(waves[0])/rate)
    print(i,stats,flush=True)
    with wave.open(str(dest/f"{i:02}.wav"),"wb") as w:
        w.setparams((1,2,rate,0,"NONE",""))
        w.writeframes((np.clip(waves[0],-1,1)*32767).astype('<i2').tobytes())
    (dest/f"{i:02}.json").write_text(json.dumps(stats))
    if i==1 and elapsed>21:
        break

import torch,numpy as np, wave, random,sys
from pathlib import Path
from voice_phrases import prompts

def measure(x):
    frames=np.lib.stride_tricks.sliding_window_view(x[::4],600)[::240]
    frames=frames[np.std(frames,axis=1)>.02]
    cor=np.fft.irfft(np.abs(np.fft.rfft(frames,n=1200))**2,axis=1)
    cor/=cor[:,:1]
    inds=np.argmax(cor[:,32:150],axis=1)+32
    inds=inds[cor[np.arange(len(inds)),inds]>.35]
    return np.round(np.percentile(12000/inds,[20,50,80])).astype(int).tolist() if len(inds) else [0]*3
def seed(i):
    torch.manual_seed(i)
    np.random.seed(i)
    random.seed(i)
if __name__=="__main__":
    torch.set_num_threads(3)
    path=Path("target/tts-assets/pool")
    path.mkdir(exist_ok=True)
    m=torch.package.PackageImporter("target/tts-assets/v4_ru.pt").load_pickle("tts_models","model")
    with torch.inference_mode():
        for i in range(60):
            seed(i)
            x=m.apply_tts(text=prompts[1],speaker="random",sample_rate=48000).numpy()
            m.save_random_voice(str(path/f"{i}.pt"))
            print(i,measure(x),round(float(len(x)/48000),1),flush=True)
            with wave.open(str(path/f"{i}.wav"),"wb") as w:
                w.setparams((1,2,48000,0,"NONE",""))
                w.writeframes((np.clip(x,-1,1)*32767).astype('<i2').tobytes())

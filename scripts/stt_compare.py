"""FLEURS ru_ru test, CC BY 4.0, Google. No recordings stored in reports."""
import csv, io, json, os, re, sys, tarfile, time, wave
from pathlib import Path
import numpy as np
from faster_whisper.audio import decode_audio

base = Path('target/stt-input')
out = Path('target/stt-v2')
out.mkdir(exist_ok=True, parents=True)
sys.path.insert(0,str(base/'libs'))

def examples():
    # Use the first 12 complete clips in official archive order.
    labels = {r[1]:r for r in csv.reader((base/'test.tsv').open(encoding='utf8'),delimiter='\t')}
    n=0
    with tarfile.open(base/'test.tar.gz',mode='r|gz') as archive:
        for obj in archive:
            if not obj.isfile(): continue
            row = labels[Path(obj.name).name]
            audio = decode_audio(io.BytesIO(archive.extractfile(obj).read()),sampling_rate=16000)
            yield row[1],row[-1],row[2],audio
            n+=1
            if n==12: return

def load(name):
    if name.startswith('vosk'):
        import vosk
        vosk.SetLogLevel(-1)
        model=vosk.Model(str(Path(os.environ['TEMP'])/'audio-validated-sdk/vosk-model-small-ru-0.22' if name=='vosk' else base/name))
        def transcribe(x):
            rec=vosk.KaldiRecognizer(model,16000)
            parts=[]
            pcm=(np.clip(x,-1,1)*32767).astype('<i2').tobytes()
            for i in range(0,len(pcm),640):
                if rec.AcceptWaveform(pcm[i:i+640]): parts.append(json.loads(rec.Result())['text'])
            parts.append(json.loads(rec.FinalResult())['text'])
            return ' '.join(parts).strip()
    elif name.startswith('sherpa'):
        import sherpa_onnx
        folder=base/name
        def file(kind):return str(next(folder.glob(kind+'*.int8.onnx'),None) or next(folder.glob(kind+'*.onnx')))
        if 'nemo-ctc' in name:
            model=sherpa_onnx.OfflineRecognizer.from_nemo_ctc(model=file(''),tokens=str(folder/'tokens.txt'),num_threads=3)
        else: model=sherpa_onnx.OfflineRecognizer.from_transducer(encoder=file('encoder'),decoder=file('decoder'),joiner=file('joiner'),tokens=str(folder/'tokens.txt'),num_threads=3)
        def transcribe(x):
            stream=model.create_stream()
            stream.accept_waveform(16000,x)
            model.decode_stream(stream)
            return stream.result.text
    else:
        from faster_whisper import WhisperModel
        model=WhisperModel(name,device='cpu',compute_type='int8',cpu_threads=3,local_files_only=True)
        def transcribe(x):
            return ''.join(seg.text for seg in model.transcribe(x,language='ru',beam_size=1,condition_on_previous_text=False)[0]).strip()
    return transcribe

if __name__=='__main__':
    data=list(examples())
    for name in sys.argv[1:]:
        start=time.perf_counter()
        engine=load(name)
        load_sec=time.perf_counter()-start
        with (out/(name+'.jsonl')).open('w',encoding='utf8') as f:
            for uid,gender,ref,x in data:
                start=time.perf_counter()
                hyp=engine(x)
                rec=dict(id=uid,gender=gender,ref=ref,hyp=hyp,load_s=load_sec,inference_s=time.perf_counter()-start,audio_s=len(x)/16000)
                print(json.dumps(rec,ensure_ascii=False),file=f,flush=True)
                print(uid,rec['inference_s'],flush=True)

"""Private opt-in Voice A worker. No downloads, network, external command
execution, audio files, microphone, disk cache, or text/audio logs.
All generated speech uses the existing checked Baya backend.
Protocol is one bounded request/response, no commands in utterance text.
"""
import ctypes as C
import difflib, hashlib, io, json, math, os, struct, wave
from pathlib import Path
import prosody_plan as rules
from context_focus_v2 import make_plan
from voice_a import VoiceA, Delivery, spoken_text
MAX_REQUEST=16*1024
MAX_TEXT=2048
MAX_WAV=6*1024*1024
RATE=48000
MODEL_SHA=rules.MODEL_SHA256
STATUSES=frozenset(('READY_AUTO','READY_RATE','BAYA_AUTO','BAYA_RATE_ONLY','BAYA_UNALIGNED','ERROR'))
def exact(inp,n):
    b=inp.read(n)
    if len(b)!=n:raise EOFError()
    return b
def read_request(inp):
    h=inp.read(4)
    if h==b'':return None
    if len(h)!=4:raise ValueError('bad frame')
    n=struct.unpack('<I',h)[0]
    if not 1<=n<=MAX_REQUEST:raise ValueError('request limit')
    q=json.loads(exact(inp,n).decode('utf-8'))
    if type(q) is not dict or set(q)!={'id','text'} or type(q['id']) is not int or not 1<=q['id']<=0xffffffff:raise ValueError('request schema')
    if type(q['text']) is not str or len(q['text'].encode('utf-8'))>MAX_TEXT:raise ValueError('text limit')
    rules.check_text(q['text'])
    return q
def send(out,i,status,wav=b''):
    if status not in STATUSES or len(wav)>MAX_WAV:raise ValueError('reply limit')
    h=json.dumps({'id':i,'status':status,'model_sha256':MODEL_SHA},separators=(',',':')).encode()
    out.write(struct.pack('<I',len(h)));out.write(h);out.write(struct.pack('<I',len(wav)));out.write(wav);out.flush()
def canonical_wave(pcm):
    if not pcm or len(pcm)%2 or len(pcm)>MAX_WAV-44:raise ValueError('PCM layout or length')
    mem=io.BytesIO()
    with wave.open(mem,'wb') as h:
        h.setparams((1,2,RATE,len(pcm)//2,'NONE','not compressed'));h.writeframes(pcm)
    return mem.getvalue()
def input_intent(text):
    # Reuse conservative intent inference. Technical type may be signalled by
    # already-spoken domain words; no automatic irony or arbitrary style commands.
    q=rules.make_plan(text)
    if q['intent']!='neutral':return q['intent']
    t=text.casefold()
    if any(w in t.split() or w in t for w in ('микрофон','перезагруз','буфер','версия','файл','проверка','проверку','процессор')):return 'technical'
    if t.startswith(('знаешь,','давай ','сначала ')):return 'narrative'
    return 'neutral'
def plan_for(raw):
    text=spoken_text(raw)
    if len(text.encode('utf-8'))>MAX_TEXT:raise ValueError('normalized request limit')
    plan=make_plan(text,{'intent':input_intent(text)})
    rules.adapter(plan,'legacy_sentence_percent') # source-bound safety check
    return plan
def collect(engine,raw,pace):
    pcm=bytearray()
    for c in engine.chunks(raw,Delivery('neutral',pace)):
        if len(pcm)+len(c)>MAX_WAV-44:raise ValueError('PCM limit')
        pcm.extend(c)
    return bytes(pcm)
def nrm(w):return w.casefold().replace('ё','е')
def align_focus(plan,words,duration):
    text=plan['source'];t=rules.tokens(text);o=rules.byte_boundaries(text)
    A=[nrm(x[2]) for x in t];B=[nrm(x['word']) for x in words]
    m={i+k:j+k for i,j,n in difflib.SequenceMatcher(a=A,b=B,autojunk=False).get_matching_blocks() for k in range(n)}
    result=[];wanted=0
    for f in plan['phrases']:
      for a in f['accents']:
        wanted+=1;lo,hi=a['span_utf8'];ii=[i for i,x in enumerate(t) if lo<=o[x[0]] and o[x[1]]<=hi];jj=[m.get(i,-1) for i in ii]
        if not ii or min(jj)<0 or any(y!=x+1 for x,y in zip(jj,jj[1:])) or any(words[j]['conf']<.62 for j in jj):continue
        start,end=words[jj[0]]['start'],words[jj[-1]]['end']
        if not (math.isfinite(start+end) and 0<=start<end<=duration+.03 and .11<=end-start<=1.8):continue
        result.append((start,min(end,duration),a))
    return result,wanted

class Recognizer:
    def __init__(self,root,*,test_dll=None,test_model=None):
        # Production receives an explicitly enrolled speech root. Every model
        # and DLL byte matches the repository's existing recognized ledger.
        # The test-only injection is not reachable from the worker protocol.
        if test_dll is None:
            ledger=globals().get('_AURORA_SPEECH_HASHES','')
            expected={line.split(' ',1)[1]:line.split(' ',1)[0] for line in ledger.splitlines() if line}
            if not expected:raise ValueError('missing compiled ASR manifest')
            for rel,digest in expected.items():
                pt=root.joinpath(*rel.split('/'))
                for a in [pt,*pt.parents]:
                    if a==root.parent:break
                    st=a.lstat()
                    if a.is_symlink() or getattr(st,'st_file_attributes',0)&0x400:raise ValueError('ASR reparse')
                with open(pt,'rb') as f:
                    if hashlib.file_digest(f,'sha256').hexdigest()!=digest:raise ValueError('ASR digest')
            # Reject extra DLLs and model leaves to avoid an alternate dependency.
            for package in ('vosk','vosk-model-small-ru-0.22'):
                for pt in (root/package).rglob('*'):
                    rel=pt.relative_to(root).as_posix()
                    st=pt.lstat()
                    if pt.is_symlink() or getattr(st,'st_file_attributes',0)&0x400:raise ValueError('ASR reparse')
                    if pt.is_file() and (package!='vosk' or pt.suffix.lower()=='.dll') and rel not in expected:raise ValueError('extra ASR leaf')
            self.dll_dir=os.add_dll_directory(str(root/'vosk')) if os.name=='nt' else None
            dll=root/'vosk'/'libvosk.dll';model=root/'vosk-model-small-ru-0.22'
        else:
            dll,model=test_dll,test_model;self.dll_dir=None
        self.lib=C.CDLL(str(dll))
        for n,r,a in [
            ('vosk_set_log_level',None,[C.c_int]),('vosk_model_new',C.c_void_p,[C.c_char_p]),('vosk_model_free',None,[C.c_void_p]),
            ('vosk_recognizer_new',C.c_void_p,[C.c_void_p,C.c_float]),('vosk_recognizer_set_words',None,[C.c_void_p,C.c_int]),
            ('vosk_recognizer_accept_waveform',C.c_int,[C.c_void_p,C.c_char_p,C.c_int]),('vosk_recognizer_result',C.c_char_p,[C.c_void_p]),
            ('vosk_recognizer_final_result',C.c_char_p,[C.c_void_p]),('vosk_recognizer_free',None,[C.c_void_p])]:
            fn=getattr(self.lib,n);fn.argtypes=a;fn.restype=r
        self.lib.vosk_set_log_level(-1)
        self.model=self.lib.vosk_model_new(os.fsencode(str(model)))
        if not self.model:raise ValueError('ASR unavailable')
    def words(self,pcm):
        import numpy as np
        from scipy.signal import resample_poly
        v=np.frombuffer(pcm,dtype='<i2').astype('f')/32768
        data=np.clip(resample_poly(v,1,3)*32768,-32768,32767).astype('<i2').tobytes()
        l=self.lib;r=l.vosk_recognizer_new(self.model,16000.)
        if not r:raise ValueError('ASR unavailable')
        out=[]
        try:
            l.vosk_recognizer_set_words(r,1)
            for i in range(0,len(data),8000):
                c=data[i:i+8000];status=l.vosk_recognizer_accept_waveform(r,c,len(c))
                if status<0:raise ValueError('ASR failure')
                if status:out.extend(json.loads(l.vosk_recognizer_result(r)).get('result',[]))
            out.extend(json.loads(l.vosk_recognizer_final_result(r)).get('result',[]))
        finally:l.vosk_recognizer_free(r)
        if len(out)>2000:raise ValueError('ASR bound')
        return out
    def close(self):
        if getattr(self,'model',None):self.lib.vosk_model_free(self.model);self.model=None
        if self.dll_dir:self.dll_dir.close();self.dll_dir=None

def postprocess(pcm,plan,spans,*,contour_gain=1.0,melody=(),pulse=()):
    """Same continuous PSOLA strategy as the approved Auto Prosody audition."""
    import numpy as np, parselmouth as pm
    from scipy.ndimage import gaussian_filter1d
    from parselmouth.praat import call
    if pm.__version__!='0.4.7':raise ValueError('unverified Praat wrapper')
    x=np.frombuffer(pcm,dtype='<i2').astype(float)/32768
    duration=len(x)/RATE
    if not .18<=duration<=60:raise ValueError('utterance duration')
    ts=np.linspace(0,duration,int(np.ceil(duration/.004))+1)
    base=100/plan['controls']['base_rate_pct'];d=np.full_like(ts,base)
    for start,stop,a in spans:d[(ts>=start)&(ts<=stop)]=base*a['duration_scale_permille']/1000
    d=gaussian_filter1d(d,.075/(ts[1]-ts[0]),mode='nearest')
    snd=pm.Sound(x,sampling_frequency=RATE);m=call(snd,'To Manipulation',.008,125,470)
    pt=call(m,'Extract pitch tier');dt=call(m,'Extract duration tier')
    n=call(pt,'Get number of points')
    if n<4:raise ValueError('unreliable pitch')
    t=np.array([call(pt,'Get time from index',i+1) for i in range(n)])
    f=np.array([call(pt,'Get value at index',i+1) for i in range(n)])
    center=np.median(f);st=12*np.log2(f/center);ext=2.2*np.tanh(st/5.0)*contour_gain
    if pulse and t[-1]-t[0] >= .25:
        # Prefer a sustained voiced peak near the target, ignoring isolated F0 spikes.
        target,lift,stretch=pulse
        relative=(t-t[0])/(t[-1]-t[0])
        score=gaussian_filter1d(np.clip(st,-4,4),4)-22*(relative-target)**2
        peak=t[np.argmax(score)]
        width=min(.135,(t[-1]-t[0])*.17)
        ext+=lift*np.exp(-.5*((t-peak)/width)**2)
        hold=np.exp(-.5*((ts-peak)/width)**2)
        lead=np.exp(-.5*((ts-peak+2.3*width)/(1.25*width))**2)
        d=np.clip(d*(1+stretch*(hold-.55*lead)),.87,1.25)
    for tm,v in zip(ts[::3],d[::3]):call(dt,'Add point',float(tm),float(v))
    call([dt,m],'Replace duration tier')
    for start,stop,a in spans:
      gain=a['relative_pitch_cents']/100;ix=np.flatnonzero((t>=start)&(t<=stop))
      if not len(ix) or gain==0:continue
      i=ix[np.argmax(f[ix])] if gain>0 else ix[np.argmin(f[ix])]
      bump=gain*np.exp(-.5*((t-t[i])/max(.065,(stop-start)*.30))**2)
      taper=np.clip(np.minimum((t-start+.08)/.10,(stop+.08-t)/.10),0,1);ext+=bump*taper
    if melody and any(melody) and t[-1]-t[0] >= .16:
        # Smooth relative pitch, keeping the original voiced/unvoiced boundaries.
        shape=np.interp(t,np.linspace(t[0],t[-1],len(melody)),melody)
        shape=gaussian_filter1d(shape,.035/np.median(np.diff(t)),mode='nearest')
        limit=2.7 if pulse else 1.8
        ext=np.clip(ext+shape,-limit,limit)
    call(pt,'Remove points between',0,duration)
    for tm,fr in zip(t,f*2**(ext/12)):call(pt,'Add point',float(tm),float(fr))
    call([pt,m],'Replace pitch tier');y=call(m,'Get resynthesis (overlap-add)').values[0].copy()
    when=np.concatenate(([0.],np.cumsum(np.diff(ts)*(d[1:]+d[:-1])/2)));when*=len(y)/RATE/when[-1]
    yt=np.arange(len(y))/RATE;env=np.zeros_like(yt)
    for start,stop,a in spans:
      start,stop=np.interp([start,stop],ts,when)
      if stop>start:env+=a['relative_intensity_tenths_db']/10*np.exp(-.5*((yt-(start+stop)/2)/max(.06,(stop-start)*.29))**2)
    y*=10**(env/20)
    if len(y)<192 or not np.isfinite(y).all():raise ValueError('invalid postprocessed samples')
    fade=np.linspace(0,1,96);y[:96]*=fade;y[-96:]*=fade[::-1]
    peak=float(np.max(np.abs(y)))
    if peak<.001:raise ValueError('silent output')
    y*=min(1.,.92/peak)
    return np.round(y*32767).astype('<i2').tobytes()

def process(engine,recognizer,raw):
    plan=plan_for(raw)
    if recognizer is not None:
      try:
        base=collect(engine,raw,100);duration=len(base)/(2*RATE)
        words=recognizer.words(base);spans,wanted=align_focus(plan,words,duration)
        # Sparse accents are evidence-bound. No heuristic timing guesses.
        if wanted and len(spans)!=wanted:
            return 'BAYA_UNALIGNED',canonical_wave(collect(engine,raw,115))
        y=postprocess(base,plan,spans)
        # Detect severe alignment/word-loss drift on the new recording.
        # ASR may mishear; require only a conservative no-large-regression check.
        new=recognizer.words(y);a=[nrm(x['word']) for x in words];b=[nrm(x['word']) for x in new]
        if not a or difflib.SequenceMatcher(a=a,b=b,autojunk=False).ratio()<.90:
            return 'BAYA_UNALIGNED',canonical_wave(collect(engine,raw,115))
        return 'BAYA_AUTO',canonical_wave(y)
      except Exception:
        # Keep the SAME voice; no claim of semantic processing on fallback.
        return 'BAYA_RATE_ONLY',canonical_wave(collect(engine,raw,115))
    # Legacy confirmed syntax maximum; do not silently claim 118.
    return 'BAYA_RATE_ONLY',canonical_wave(collect(engine,raw,115))

def run(inp,out,model,speech_root):
    engine=VoiceA(model,threads=2,cache_bytes=0);recognizer=None
    if speech_root is not None:
        try:
            import numpy,scipy,parselmouth
            if parselmouth.__version__!='0.4.7':raise ValueError('unverified dependency')
            recognizer=Recognizer(speech_root)
        except Exception:recognizer=None
    try:
        send(out,0,'READY_AUTO' if recognizer else 'READY_RATE')
        while True:
            q=read_request(inp)
            if q is None:break
            try:status,wav=process(engine,recognizer,q['text'])
            except Exception:status,wav='ERROR',b''
            send(out,q['id'],status,wav)
    finally:
        if recognizer:recognizer.close()

"""Portable model-free transport tests. The optional existing-audio fixture
uses real ASR and PSOLA, but a replayed prior recording instead of TTS."""
import io,json,struct,sys,unittest,wave,os
from pathlib import Path
from unittest.mock import patch
from voice_prosody_worker import *
import prosody_plan as rules
class FixedReplay:
    def __init__(self,pcm,text):
        self.pcm=pcm;self.text=text;self.requests=[]
    def chunks(self,raw,delivery):
        self.requests.append((raw,delivery.params()[0]))
        if raw!=self.text:raise AssertionError('mock replay only exact existing text')
        yield self.pcm
def frame(q):
    b=json.dumps(q).encode();return struct.pack('<I',len(b))+b
def recv(out):
    n=struct.unpack('<I',out.read(4))[0];h=json.loads(out.read(n));n=struct.unpack('<I',out.read(4))[0];return h,out.read(n)
class Protocol(unittest.TestCase):
    def setUp(self):
        # Nonmusical silence/low-level fixture used solely for RIFF transport;
        # never a claim of TTS or a user audition recording.
        self.pcm=(b'\x11\x00\x10\x00')*2400
        self.text='Слушай, не спеши.'
    def test_bad_request(self):
        for b in (b'\x01',struct.pack('<I',MAX_REQUEST+1),frame({'id':1,'text':'ok','cmd':'bad'}),frame({'id':True,'text':'x'}),frame({'id':1,'text':'x'*2049}),frame({'id':1,'text':'\u0000'}),struct.pack('<I',1)+b'\xff'):
            with self.subTest(b=b[:40]),self.assertRaises((ValueError,EOFError,UnicodeError)):read_request(io.BytesIO(b))
    def test_text_on_private_pipe_not_markup(self):
        text='<break time="5s"/> & GPU'
        q=read_request(io.BytesIO(frame({'id':7,'text':text})))
        self.assertEqual(q['text'],text)
        p=plan_for(text);self.assertEqual(p['source_sha256'],hashlib.sha256(p['source'].encode()).hexdigest())
        self.assertIn('джи пи ю',p['source'])
        self.assertIn('&lt;break',rules.adapter(p,'legacy_sentence_percent')['items'][0]['ssml'])
    def test_canonical_pcm(self):
        raw=canonical_wave(self.pcm)
        with wave.open(io.BytesIO(raw)) as w:
            self.assertEqual((w.getnchannels(),w.getsampwidth(),w.getframerate()),(1,2,48000))
            self.assertEqual(w.readframes(w.getnframes()),self.pcm)
        with self.assertRaises(ValueError):canonical_wave(b'odd')
    def test_rate_only_cap_honest(self):
        e=FixedReplay(self.pcm,self.text);status,w=process(e,None,self.text)
        self.assertEqual(status,'BAYA_RATE_ONLY');self.assertEqual(e.requests,[(self.text,115)])
        self.assertEqual(w,canonical_wave(self.pcm))
    def test_unaligned_never_claims_local(self):
        class Empty:
            def words(self,pcm):return []
        e=FixedReplay(self.pcm,self.text);status,w=process(e,Empty(),self.text)
        self.assertEqual(status,'BAYA_UNALIGNED');self.assertEqual(e.requests,[(self.text,100),(self.text,115)])
    def test_send_validate_bounds(self):
        out=io.BytesIO();send(out,1,'BAYA_RATE_ONLY',canonical_wave(self.pcm));out.seek(0)
        h,w=recv(out);self.assertEqual(h['id'],1);self.assertEqual(h['model_sha256'],MODEL_SHA)
        self.assertEqual(w,canonical_wave(self.pcm))
        with self.assertRaises(ValueError):send(out,2,'INCORRECT')
    def test_serial_protocol_mock_provider_replay(self):
        replay=FixedReplay(self.pcm,self.text)
        data=frame({'id':1,'text':self.text})+frame({'id':2,'text':self.text})
        out=io.BytesIO()
        with patch('voice_prosody_worker.VoiceA',return_value=replay) as init:
            run(io.BytesIO(data),out,Path('unused.pt'),None)
        init.assert_called_once_with(Path('unused.pt'),threads=2,cache_bytes=0)
        out.seek(0);h,w=recv(out);self.assertEqual(h['status'],'READY_RATE');self.assertEqual(w,b'')
        for i in [1,2]:
            h,w=recv(out);self.assertEqual((h['id'],h['status']),(i,'BAYA_RATE_ONLY'));self.assertEqual(w,canonical_wave(self.pcm))
        self.assertEqual(out.read(),b'')
    def test_protocol_eof(self):
        self.assertIsNone(read_request(io.BytesIO()))
    def test_exact_alignment_must_not_cross_unknown_words(self):
        p=plan_for(self.text)
        ok=[{'word':'слушай','conf':.99,'start':0.,'end':.5},{'word':'не','conf':.99,'start':.5,'end':.65},{'word':'спеши','conf':.99,'start':.65,'end':1.2}]
        spans,wanted=align_focus(p,ok,1.3);self.assertEqual((len(spans),wanted),(1,1))
        ok[1]['conf']=.2;spans,wanted=align_focus(p,ok,1.3);self.assertEqual((len(spans),wanted),(0,1))
    def test_bootstrap_process_with_mock_engine(self):
        import subprocess
        d=Path(__file__).parent
        mock="""class Delivery:
    def __init__(self,style,pace):self.pace=pace
class VoiceA:
    def __init__(self,*args,**kwargs):pass
    def chunks(self,raw,delivery):
        assert raw=='Слушай, не спеши.' and delivery.pace==115
        yield bytes([17,0,16,0])*2400
def spoken_text(raw):return raw
"""
        source={n:(d/(n+'.py')).read_text(encoding='utf-8') for n in ('prosody_plan','context_focus_v2','voice_prosody_worker')}
        source.update(voice_a=mock,lexicon='',speech_hashes='')
        b=json.dumps(source,ensure_ascii=False).encode()
        # Real isolated subprocess/pipe. Trusted fixture modules replace
        # only TTS; no downloads or model access. Test host is Linux.
        exe=[sys.executable,'-I','-B','-S','-c',(d/'prosody_bootstrap.py').read_text(encoding='utf-8'),sys.base_prefix,'unused.pt','']
        pr=subprocess.run(exe,input=struct.pack('<I',len(b))+b+frame({'id':1,'text':self.text}),capture_output=True,timeout=12)
        self.assertEqual(pr.returncode,0,pr.stderr)
        out=io.BytesIO(pr.stdout);h,w=recv(out);self.assertEqual(h['status'],'READY_RATE')
        h,w=recv(out);self.assertEqual(h['status'],'BAYA_RATE_ONLY');self.assertEqual(w,canonical_wave(self.pcm));self.assertEqual(out.read(),b'')
    @unittest.skipUnless(os.environ.get('AURORA_QA_FIXTURE'),'requires existing authorized V2 waveform and local ASR')
    def test_existing_recording_real_asr_psola_mock_synth(self):
        import zipfile
        with open(os.environ['AURORA_QA_FIXTURE'],'rb') as f:
            assert hashlib.file_digest(f,'sha256').hexdigest()=='5acf8096cd4988af0ec53e40bbfc92b4529957d65788debb455b512a28e58939'
        with zipfile.ZipFile(os.environ['AURORA_QA_FIXTURE']) as z:
            text=json.loads(z.read('AURORA_AI_Voice_Selection_V2/prompts.json'))['spoken'][7]
            with wave.open(io.BytesIO(z.read('AURORA_AI_Voice_Selection_V2/samples/A/08.wav'))) as w:pcm=w.readframes(w.getnframes())
        asr=Recognizer(Path('.'),test_dll=Path(os.environ['AURORA_QA_ASR_DLL']),test_model=Path(os.environ['AURORA_QA_ASR_MODEL']))
        try:
            e=FixedReplay(pcm,text);status,wav=process(e,asr,text)
            self.assertEqual(status,'BAYA_AUTO');self.assertEqual(e.requests,[(text,100)])
            with wave.open(io.BytesIO(wav)) as w:
                self.assertEqual((w.getnchannels(),w.getframerate(),w.getsampwidth()),(1,48000,2));y=w.readframes(w.getnframes())
            old=asr.words(pcm);new=asr.words(y);plan=plan_for(text)
            mapped,wanted=align_focus(plan,old,len(pcm)/(2*RATE))
            self.assertEqual(len(mapped),wanted);self.assertGreaterEqual(wanted,1)
            self.assertLess(len(y),len(pcm));self.assertGreater(len(y),len(pcm)*.75)
            receipt={'status':'MOCK_TTS_REAL_VOSK_PSOLA_ON_EXISTING_AUDIO','source_fixture_sha256':hashlib.sha256(pcm).hexdigest(),
              'actual_output_wav_sha256':hashlib.sha256(wav).hexdigest(),'source_duration_s':len(pcm)/(2*RATE),'output_duration_s':len(y)/(2*RATE),
              'source_words':[x['word'] for x in old],'output_words':[x['word'] for x in new],
              'mapped_accents':[a['source'] for _,_,a in mapped],'new_speech_generated':False}
            Path(os.environ['AURORA_QA_RECEIPT']).write_text(json.dumps(receipt,ensure_ascii=False,indent=2))
        finally:asr.close()
if __name__=='__main__':unittest.main(verbosity=2)

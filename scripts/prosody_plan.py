"""Aurora Prosody Engine — TEXT-ONLY offline experimental plan (v1).
No synthesis, no model access, no framework or external dependencies.
Plan spans are half-open UTF-8 byte ranges bound to an exact raw source digest.
The LLM or caller may propose an intent and a validated source-span hint; neither
may supply raw SSML, speaker replacements, output markup, executable paths, or
unbounded acoustic values. All providers fail closed to descriptive results.
"""
from __future__ import annotations

import argparse
import dataclasses
import hashlib
import json
import re
import sys
import unicodedata
from collections import Counter
from xml.sax.saxutils import escape
from typing import Optional

MAX_BYTES = 8000
MAX_PHRASE_CHARS = 320
MAX_PHRASES = 96
SPEAKER = 'baya'
MODEL = 'silero-v5_6_ru'
MODEL_SHA256 = '04cc9b1d08ce38bcaa9d02c488d80d3e6806d17f7eaa7c95982f36a3cbf50b2e'
INTENTS = ('neutral', 'technical', 'success', 'doubt', 'error', 'clarification', 'empathy', 'irony', 'surprise', 'narrative')
ABBREVIATIONS = frozenset(('г','ул','стр','рис','им','т','д','п','напр','др','руб','коп','см','м','кв'))
FUNCTION = frozenset('и а но да не ни бы уж я мы ты вы он она они это вот ну же в во на с со к по от до у из о об про за над под для при или как что чтобы если когда ли то там тут мне тебе меня тебя'.split())
QUESTION = frozenset(('что','как','когда','кто','где','почему','зачем','куда','сколько','какой','какая','какие','чей','чья','чьи'))
# One non-whitespace protected run: literal code, URL, e-mail, path, markup,
# version/decimal, Windows drive or technical dotted name. No focus inside it.
PROTECTED_RE = re.compile(
    r'`[^`\n]*`'
    r'|<[^<>\n]*>'
    r'|(?:(?:https?://|www\.)[^\s<>"«»]+)'
    r'|(?:\b[\w.+-]+@[\w.-]+\.[A-Za-z]{2,})'
    r'|(?:\b[A-Za-z]:[\\/][^\s<>"«»]*)'
    r'|(?:\b\d+(?:[.,]\d+)+(?!\w))'
    r'|(?:\b[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z][A-Za-z0-9_]*)+)'
    r'|(?:\B\.[A-Za-z][A-Za-z0-9_]+)'
)
TOKEN_RE = re.compile(r'[^\W_]+(?:[-‑][^\W_]+)*(?:[\u0300-\u036f]+)?', re.UNICODE)
ENDING = re.compile(r'[.!?…]+[»”"\)\]]*(?=\s|$)')
CLAUSE_COMMA = re.compile(r'[,;:]|\n+|[—–](?=\s)')
CONJUNCTIONS = frozenset(('но','а','зато','потому','хотя','если','когда','чтобы','тогда','поэтому','или'))
# Finite curated intros. Unknown semantics remain neutral rather than guessing
# that a text is sarcastic or affectively certain. Context is only an intent hint.
INFER = (
    ('empathy', ('не спеши','не переживай','я рядом','всё в порядке')),
    ('doubt', ('не уверена','не уверен','возможно','мне кажется','похоже')),
    ('error', ('не удалось','ошибка','недоступен','не найден','не найдена')),
    ('success', ('получилось','удалось','успешно','готово','сохранила')),
    ('surprise', ('ничего себе','вот это да')),
)
RULES = {
 'neutral': (('только',),('ровно',),('без изменений',),('не обязательно',)),
 'technical': (('без перезагрузки',),('без потери данных',),('не удаляй',),('точную версию',),('в режиме чтения',),('девяносто процентов',),('двадцать три',)),
 'success': (('получилось',),('успешно',),('готово',),('сохранила',),('завершено',),('завершены',)),
 'doubt': (('не уверена',),('не уверен',),('проверю',),('возможно',),('похоже',)),
 'error': (('не удалось',),('недоступен',),('недоступна',),('не найден',),('не найдена',),('ошибка',)),
 'clarification': (('до обновления',),('после обновления',),('сейчас',),('потом',),('сохранять',),('отменить',)),
 'empathy': (('не спеши',),('не переживай',),('я рядом',),('отдохнуть',)),
 'irony': (('двадцать три',),('одна',),('всего лишь',),('конечно',)),
 'surprise': (('ничего себе',),('не ожидала',),('вот это да',),('неожиданно',)),
 'narrative': (('впервые',),('сначала',),('вдруг',),('в итоге',),('в конце',),('только потом',)),
}
# Policy: values are tuning hypotheses, NOT acoustic facts nor accepted defaults.
# Smart Accent previously demonstrated 0.85 duration scale (=1.17647 speed)
# and 12–17% slower emphasized spans relative to a uniform control.
PROFILES = {
 'smart_experiment': {'base_rate_pct':118,'accent_duration_permille':1150,'pitch_max_cents':65,'pause_target_ms':110,'intensity_max_tenths_db':6},
 'research_hypothesis': {'base_rate_pct':108,'accent_duration_permille':1150,'pitch_max_cents':150,'pause_target_ms':130,'intensity_max_tenths_db':6},
}
RANGES = {'base_rate_pct':(100,120), 'accent_duration_permille':(1000,1180),
          'pitch_max_cents':(0,150),'pause_target_ms':(0,160),'intensity_max_tenths_db':(0,10)}
# Transport needs only a closed enum and source ranges, not arbitrary XML.
CAPS = ('legacy_sentence_percent','documented_local_probe','plain_text')

class PlanError(ValueError): pass

def _require(ok, msg):
    if not ok: raise PlanError(msg)

def check_text(s):
    _require(isinstance(s,str), 'text must be a string')
    _require(len(s)<=MAX_BYTES,'source too long')
    # Bidi overrides and noncharacters must not pass an XML/offset boundary.
    # Preserve ordinary Unicode, combining marks, emoji, ZWJ and ZWNJ verbatim.
    for ch in s:
        n=ord(ch)
        _require(n in (9,10,13) or n>=32,'control character')
        _require(not (0xD800<=n<=0xDFFF or 0x7F<=n<=0x9F or
                     0x202A<=n<=0x202E or 0x2066<=n<=0x2069 or
                     n in (0x200E,0x200F,0x061C) or
                     n&0xFFFF in (0xFFFE,0xFFFF)), 'invalid XML or ambiguous bidi input')
    raw=s.encode('utf-8')
    _require(0<len(raw)<=MAX_BYTES and bool(s.strip()),'1–8000 UTF-8 bytes required')
    return raw

def _key(s):return unicodedata.normalize('NFC',s).casefold().replace('ё','е')
def _sha(b):return hashlib.sha256(b).hexdigest()

def byte_boundaries(s):
    offsets=[0]
    for c in s: offsets.append(offsets[-1]+len(c.encode('utf-8')))
    return offsets

def span(offsets,a,b):return [offsets[a],offsets[b]]
def _slice(raw,r):
    _require(type(r) is list and len(r)==2 and all(type(x) is int for x in r),'invalid span')
    a,b=r;_require(0<=a<=b<=len(raw),'span outside source')
    try:return raw[a:b].decode('utf-8')
    except UnicodeDecodeError as e:raise PlanError('span not at UTF-8 boundary') from e

def _protected(s):
    out=[]
    for m in PROTECTED_RE.finditer(s):
        a,b=m.span()
        # only trim conventional trailing URL/path/technical sentence punctuation
        if s[a]!='<' and s[a]!='`':
            while b>a and s[b-1] in '.,!?;:»”)]':b-=1
        if b>a:out.append((a,b))
    return out

def _inside(pos, protected):return any(a<=pos<b for a,b in protected)
def _overlap(a,b,protected):return any(a<y and b>x for x,y in protected)
def tokens(s,a=0,b=None,protected=()):
    if b is None:b=len(s)
    out=[]
    for m in TOKEN_RE.finditer(s,a,b):
        x,y=m.span()
        # Keep decomposed unicode combining marks *within* a word, including
        # letters following marks: use linear expansion into adjoining letters.
        if out and x<out[-1][1]:continue
        while y<b and (unicodedata.category(s[y]).startswith('M') or s[y].isalnum() and
                       y>x and unicodedata.category(s[y-1]).startswith('M')):
            y+=1
        # After the letter above, continue same lexical word without creating
        # subsequent fragment due a combining mark in its middle.
        while y<b and y>x and (s[y].isalnum() or unicodedata.category(s[y]).startswith('M')):
            y+=1
        out.append((x,y,_key(s[x:y]),_overlap(x,y,protected)))
    return out

def _abbrev(s,p):
    m=re.search(r'([^\W\d_]+)$',s[:p])
    if not m:return False
    x=m[1]
    return _key(x) in ABBREVIATIONS or (len(x)==1 and x.isupper())

def partition(s, protected):
    # Precompute complete sentence boundary indices; protected runs are atomic.
    cuts=[]
    for m in ENDING.finditer(s):
        a,b=m.span()
        if _inside(a,protected) or (s[a:b]=='.' and _abbrev(s,a)):continue
        kind='question' if '?' in m[0] else ('exclamation' if '!' in m[0] else 'statement')
        while b<len(s) and s[b].isspace():b+=1
        cuts.append((b,kind))
    _require(len(cuts)<=MAX_PHRASES,'too many sentence boundaries')
    # Nonfinal phrases at a meaningful clause edge, not every comma.
    for m in CLAUSE_COMMA.finditer(s):
        a,b=m.span()
        if _inside(a,protected):continue
        if m[0].startswith('\n'):
            kind='paragraph'
        else:
            if a>0 and b<len(s) and s[a-1].isdigit() and s[b].isdigit():continue
            if m[0]==',':
                nextword=re.match(r'\s*([^\W\d_]+)',s[b:])
                if not nextword or _key(nextword[1]) not in CONJUNCTIONS:continue
            near_left=max([q for q,k in cuts if q<=a] or [0])
            near_right=min([q for q,k in cuts if q>a] or [len(s)])
            before=tokens(s,near_left,a,protected);after=tokens(s,b,near_right,protected)
            _next=after[0][2] if after else ''
            clause=m[0] in (';',':','—','–') or _next in CONJUNCTIONS
            if len(before)<3 or len(after)<3 or not clause:continue
            kind='continuation'
        while b<len(s) and s[b].isspace():b+=1
        cuts.append((b,kind))
        _require(len(cuts)<=MAX_PHRASES*2,'too many candidate boundaries')
    order={'statement':4,'question':4,'exclamation':4,'paragraph':3,'continuation':2}
    distinct={}
    for b,k in cuts:
        if order[k]>=order.get(distinct.get(b,''),0):distinct[b]=k
    distinct.setdefault(len(s),'end')
    result=[];start=0
    for end,kind in sorted(distinct.items()):
        if end<=start:continue
        if not s[start:end].strip():
            if result:result[-1]=(result[-1][0],end,result[-1][2])
            else:continue
            start=end;continue
        while end-start>MAX_PHRASE_CHARS:
            possibles=[i for i in range(start+1,min(end,start+MAX_PHRASE_CHARS)+1)
                       if s[i-1].isspace() and not _inside(i-1,protected) and not _inside(i,protected) and s[start:i].strip()]
            _require(bool(possibles),'unbreakable overlong phrase')
            cut=possibles[-1];result.append((start,cut,'bounded_continuation'));start=cut
        result.append((start,end,kind));start=end
    _require(result and result[0][0]==0 and result[-1][1]==len(s),'uncovered source')
    _require(len(result)<=MAX_PHRASES,'too many phrases')
    return result

def _match_at(s, ts, seq):
    found=[]
    query=tuple(_key(x) for x in seq.split()) if isinstance(seq,str) else tuple(_key(x) for x in seq)
    for i in range(len(ts)-len(query)+1):
        win=ts[i:i+len(query)]
        if tuple(t[2] for t in win)!=query or any(t[3] for t in win):continue
        # adjacent full lexemes only; not crossing punctuation, markup or line
        if any(not s[x[1]:y[0]].isspace() or '\n' in s[x[1]:y[0]] for x,y in zip(win,win[1:])):continue
        found.append((win[0][0],win[-1][1],len(win)))
    return found

def infer_intent(s,protected):
    # A finite heuristic with auditable rule labels, not comprehensive analysis.
    ts=tokens(s,protected=protected)
    for intent,seq in INFER:
        if any(_match_at(s,ts,x) for x in seq):return intent,'marker'
    if '?' in s and not all(_inside(i,protected) for i in [i for i,c in enumerate(s) if c=='?']):
        return 'clarification','question-punctuation'
    return 'neutral','neutral-fallback'

def get_controls(profile,overrides=None):
    _require(type(profile) is str and profile in PROFILES,'unknown profile')
    d=PROFILES[profile].copy()
    if overrides is not None:
        _require(type(overrides) is dict and set(overrides)<=set(RANGES),'unknown control')
        for k,v in overrides.items():
            lo,hi=RANGES[k];_require(type(v) is int and lo<=v<=hi,'out-of-range control '+k)
            d[k]=v
    return d

def parse_context(context, s, offsets, protected, parts):
    _require(context is None or type(context) is dict,'context must be an object')
    d=context or {};_require(set(d)<= {'intent','focus_utf8'},'unsupported context key')
    if 'intent' in d:
        _require(type(d['intent']) is str and d['intent'] in INTENTS,'unknown intent')
        intent,how=d['intent'],'explicit-hint'
    else:
        intent,how=infer_intent(s,protected)
    hint=None
    if 'focus_utf8' in d:
        r=d['focus_utf8'];_slice(s.encode('utf-8'),r)
        _require(r[0] in offsets and r[1] in offsets,'focus splits a codepoint')
        a,b=offsets.index(r[0]),offsets.index(r[1])
        _require(a<b and any(x<=a<b<=y for x,y,k in parts),'focus crosses phrase')
        ts=tokens(s,protected=protected);matched=[t for t in ts if t[0]>=a and t[1]<=b]
        _require(1<=len(matched)<=3 and matched[0][0]==a and matched[-1][1]==b and not any(t[3] for t in matched), 'focus is not whole unprotected words')
        _require(not any(not s[x[1]:y[0]].isspace() for x,y in zip(matched,matched[1:])),'focus crosses punctuation')
        _require(any(t[2] not in FUNCTION for t in matched),'function-word-only focus')
        hint=(a,b)
    return intent,how,hint

def choose(s,ts,intent):
    # Do not silently assume every neutral sentence requires an accent.
    for priority,key in enumerate(RULES[intent]):
        win=_match_at(s,ts,key[0])
        if win:
            a,b,n=win[0]
            if key[0]=='только':
                # "только" is a cue; accent the next meaningful full word,
                # not the particle itself, when that word is suitable.
                nexts=[t for t in ts if t[0]>=b and t[2] not in FUNCTION and not t[3]]
                if nexts and s[b:nexts[0][0]].isspace():
                    a,b=nexts[0][0:2]
                else:continue
            return a,b,'marker:'+key[0]
    # Numbers with a unit in technical context: make a meaningful value
    # stand out, but never select arbitrary version/path or bare numbers.
    if intent in ('technical','clarification'):
        for t,u in zip(ts,ts[1:]):
            if t[2].isdigit() and u[2] in ('процентов','секунд','минут','байт','файлов','мегабайт','строк') and not t[3] and not u[3] and s[t[1]:u[0]].isspace():
                return t[0],u[1],'quantity-with-unit'
    return None

def contour(kind,ts):
    if kind=='question':
        keys={x[2] for x in ts[:3]}
        return 'wh_question_flexible' if keys & QUESTION else 'question_rise_candidate'
    if kind=='continuation':return 'nonfinal_hold_or_rise'
    if kind=='bounded_continuation':return 'continue_without_added_pause'
    if kind=='exclamation':return 'natural_exclamation'
    return 'natural_completion'

def make_plan(text, context=None, profile='smart_experiment', controls=None):
    raw=check_text(text);o=byte_boundaries(text);prot=_protected(text);parts=partition(text,prot)
    d=get_controls(profile,controls);intent,why,hint=parse_context(context,text,o,prot,parts)
    ts=tokens(text,protected=prot);word_count=sum(not x[3] for x in ts)
    # Strictly sparse: one per sufficiently populated clause, overall at most
    # floor(1 per ~5 words + 1), max 6. Explicit focus receives first budget.
    max_focus=min(6,(word_count+4)//5)
    if intent in ('empathy','doubt','error') and word_count<=16: max_focus=min(1,max_focus)
    occupied=1 if hint else 0
    chunks=[]
    for i,(a,b,kind) in enumerate(parts):
        wt=tokens(text,a,b,prot);count=sum(not x[3] for x in wt);focus=None
        if hint and a<=hint[0]<hint[1]<=b:
            focus=(*hint,'explicit-checked-span')
        elif count>=2 and occupied<max_focus and not (hint and a<=hint[0]<b):
            focus=choose(text,wt,intent)
            if focus: occupied+=1
        accents=[]
        if focus:
            x,y,reason=focus
            direction=('soft_down' if intent in ('empathy','doubt','error') else ('small_up' if intent in ('success','surprise','irony','clarification','technical') else 'natural'))
            sign=-1 if direction=='soft_down' else (1 if direction=='small_up' else 0)
            gain=-1 if intent in ('empathy','error','doubt') else (1 if direction=='small_up' else 0)
            accents.append({'span_utf8':span(o,x,y),'source':text[x:y],'reason':reason,
                            'duration_scale_permille':d['accent_duration_permille'],
                            'relative_pitch_cents':sign*d['pitch_max_cents'],
                            'pitch_direction':direction,
                            'relative_intensity_tenths_db':gain*d['intensity_max_tenths_db']})
        # Desired total pause at a boundary, not a guaranteed inserted silence.
        # Avoid any additive delay to forced length truncation.
        if i==len(parts)-1 or kind in ('bounded_continuation','end'):pause=0
        elif kind=='continuation':pause=d['pause_target_ms']//2
        else:pause=d['pause_target_ms']
        chunks.append({'span_utf8':span(o,a,b),'source':text[a:b],'boundary':kind,
                       'pitch_contour':contour(kind,wt),'pause_target_ms':pause,'accents':accents})
    return {'version':1,'kind':'aurora-prosody-text-plan','source_sha256':_sha(raw),'source':text,
            'span_unit':'utf8-byte-half-open','intent':intent,'intent_origin':why,'profile_id':profile,
            'controls':d,'requested_voice':{'engine':MODEL,'speaker':SPEAKER,'model_sha256':MODEL_SHA256},
            'capability_status':'TEXT_ONLY_NO_ACOUSTIC_CLAIM','phrases':chunks,'word_count_approx':word_count,
            'limitations':['intent heuristics are not verified semantic understanding','all targets are hypotheses, not acoustic measurements',
                           'no speech synthesized; voice identity preserved only as requested configuration']}

def _validate(plan):
    _require(type(plan) is dict and plan.get('version')==1 and plan.get('kind')=='aurora-prosody-text-plan','invalid plan version')
    raw=check_text(plan.get('source'))
    _require(plan.get('source_sha256')==_sha(raw),'stale source digest')
    _require(plan.get('requested_voice')=={'engine':MODEL,'speaker':SPEAKER,'model_sha256':MODEL_SHA256}, 'unexpected voice')
    _require(plan.get('span_unit')=='utf8-byte-half-open', 'incorrect span unit')
    d=plan.get('controls');_require(type(d) is dict and set(d)==set(RANGES),'invalid controls')
    get_controls(plan.get('profile_id'),d)
    ps=plan.get('phrases');_require(type(ps) is list and 1<=len(ps)<=MAX_PHRASES,'invalid phrase count')
    a=0
    # Revalidate boundaries and accent spans supplied by an external producer.
    s=raw.decode('utf-8');o=byte_boundaries(s);pro=_protected(s);parts=partition(s,pro)
    _require(len(ps)==len(parts),'stale segmentation')
    _require(type(plan.get('intent')) is str and plan['intent'] in INTENTS,'unknown planned intent')
    _require(plan.get('capability_status')=='TEXT_ONLY_NO_ACOUSTIC_CLAIM','invalid acoustic status')
    total=0;words=sum(not x[3] for x in tokens(s,protected=pro))
    for p,(x,y,kind) in zip(ps,parts):
        _require(type(p) is dict and p.get('span_utf8')==span(o,x,y) and p.get('boundary')==kind,'invalid phrase span')
        r=p['span_utf8'];_require(r[0]==a and p.get('source')==_slice(raw,r),'broken source partition');a=r[1]
        _require(type(p.get('pause_target_ms')) is int and 0<=p['pause_target_ms']<=d['pause_target_ms'],'invalid pause')
        ac=p.get('accents');_require(type(ac) is list and len(ac)<=1,'too many accents per phrase')
        for v in ac:
            _require(type(v) is dict,'invalid accent object')
            rr=v.get('span_utf8');_slice(raw,rr)
            _require(r[0]<=rr[0]<rr[1]<=r[1] and v.get('source')==_slice(raw,rr),'bad accent source')
            parse_context({'intent':'neutral','focus_utf8':rr},s,o,pro,parts)
            _require(type(v.get('duration_scale_permille')) is int and v['duration_scale_permille']==d['accent_duration_permille'],'bad accent duration')
            _require(type(v.get('relative_pitch_cents')) is int and abs(v['relative_pitch_cents'])<=d['pitch_max_cents'],'bad pitch')
            _require(type(v.get('relative_intensity_tenths_db')) is int and abs(v['relative_intensity_tenths_db'])<=d['intensity_max_tenths_db'],'bad intensity')
            total+=1
    _require(a==len(raw) and total<=min(6,(words+4)//5),'broken coverage or focus budget')
    return raw

def xml_text(s):
    # ElementTree/XML normalizes literal CR. Use a character reference so
    # roundtrip retains exact UTF-8 text including CR/LF and combining marks.
    return escape(s, {'\r':'&#13;'})

def adapter(plan, backend):
    """Render a descriptive dispatch proposal; no engine called.
    Unknown backends reject. Existing plain text fallback is explicit, never
    silently substituted into an approved Baya plan. Documented local enum tags
    form a controlled capability probe, not production-supported numerics.
    """
    raw=_validate(plan);_require(type(backend) is str and backend in CAPS,'unknown backend capability')
    d=plan['controls'];rate=d['base_rate_pct'];items=[];caps=[]
    unimplemented=['continuous_pitch_contour','precise_pause','intensity_gain']
    if backend=='plain_text':
        return {'backend':backend,'kind':'text','original_text':plan['source'],'voice_available':False,
                'status':'BAYA_UNAVAILABLE_NO_AUTOMATIC_SUBSTITUTION','dispatch_allowed':False,'items':[{'text':plan['source']}],
                'dropped':['global_rate','local_rate','local_pitch',*unimplemented],'not_synthesized':True}
    # Internal phrase boundaries and provider-call boundaries are distinct.
    # Preserve a contextual sentence up to the existing 320 character cap.
    groups=[];first=None;last=None
    for p in plan['phrases']:
        lo,hi=p['span_utf8']
        if first is None:first=lo
        elif len(_slice(raw,[first,hi]))>MAX_PHRASE_CHARS:
            groups.append((first,last));first=lo
        last=hi
        if p['boundary'] in ('statement','question','exclamation','paragraph','end','bounded_continuation'):
            groups.append((first,last));first=last=None
    if first is not None:groups.append((first,last))
    _require(groups and groups[0][0]==0 and groups[-1][1]==len(raw),'bad provider partition')
    if backend=='legacy_sentence_percent':
        applied=min(115,rate);caps.extend(['rate_percentage_whole_fragment_only','no_local_controls'])
        items=[{'span_utf8':[lo,hi],'ssml':'<speak><prosody rate="'+str(applied)+'%">'+xml_text(_slice(raw,[lo,hi]))+'</prosody></speak>'} for lo,hi in groups]
        dropped=['local_rate','local_pitch',*unimplemented]
        if applied!=rate:dropped.append('requested_base_rate_clamped')
        status='LEGACY_SYNTAX_MATCH_ONLY_NOT_INTEGRATED';actual={'base_rate_requested_pct':rate,'base_rate_markup_pct':applied}
    else:
        # Official wiki named rates. Numeric mapping and local behavior
        # NOT verified. Do not map tiny semantic pitch values to coarse "high".
        # No nested tags, volume/emphasis invented, nor punctuation+extra pause.
        caps.extend(['official_named_rate_syntax','LOCAL_BEHAVIOR_NOT_VERIFIED'])
        focus=[a for p in plan['phrases'] for a in p['accents']] if d['accent_duration_permille']>1000 else []
        rbase='fast' if rate>=110 else 'medium'
        for a,b in groups:
            entries=[];cursor=a
            for f in focus:
                lo,hi=f['span_utf8']
                if not a<=lo<hi<=b:continue
                if cursor<lo:entries.append((rbase,_slice(raw,[cursor,lo])))
                entries.append(('medium',_slice(raw,[lo,hi])));cursor=hi
            if cursor<b:entries.append((rbase,_slice(raw,[cursor,b])))
            merged=[]
            for r,t in entries:
                if merged and merged[-1][0]==r:merged[-1]=(r,merged[-1][1]+t)
                elif t:merged.append((r,t))
            items.append({'span_utf8':[a,b],'ssml':'<speak>'+''.join('<prosody rate="'+r+'">'+xml_text(t)+'</prosody>' for r,t in merged)+'</speak>'})
        status='DOCUMENTED_LOCAL_RATE_PROBE_NOT_ACOUSTICALLY_VERIFIED'
        actual={'base_rate_requested_pct':rate,'base_rate_named_markup':rbase,'focus_rate_named_markup':'medium','numeric_mapping':'UNKNOWN'}
        dropped=['numeric_local_duration_mapping','local_pitch',*unimplemented]
        if rbase=='medium' and focus:dropped.append('local_named_rate_equals_base')
    return {'backend':backend,'kind':'ssml','requested_voice':plan['requested_voice'],'source_sha256':plan['source_sha256'],
            'status':status,'dispatch_allowed':False,'items':items,'capabilities':caps,'mapping':actual,
            'dropped':dropped,'not_synthesized':True,'note':'No waveform generated, no claim local tags preserve context or timbre. Do not send to production.'}

AB_EXPERIMENTS = {
 'A_rate':('base_rate_pct',108,118),
 'B_accent_duration':('accent_duration_permille',1000,1150),
 'C_pitch':('pitch_max_cents',0,65),
 'D_pause':('pause_target_ms',60,130),
 'E_intensity':('intensity_max_tenths_db',0,6),
}

def ab_plan(text,context,trial):
    _require(trial in AB_EXPERIMENTS,'unknown trial')
    k,a,b=AB_EXPERIMENTS[trial]
    return {'trial':trial,'only_changed_control':k,'A':make_plan(text,context,controls={k:a}),'B':make_plan(text,context,controls={k:b}),
            'status':'WRITTEN_PLAN_ONLY_NOT_AUDIO_AB'}

def main(argv=None):
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--intent',choices=INTENTS)
    p.add_argument('--profile',choices=tuple(PROFILES),default='smart_experiment')
    p.add_argument('--focus-bytes',type=int,nargs=2)
    p.add_argument('--backend',choices=CAPS)
    p.add_argument('--ab',choices=tuple(AB_EXPERIMENTS))
    args=p.parse_args(argv)
    try:
        # Read bounded UTF-8 bytes, not implicit platform encoding, preserve
        # CR/LF and source text. Refuse truncation rather than silently dropping.
        raw=sys.stdin.buffer.read(MAX_BYTES+1)
        _require(len(raw)<=MAX_BYTES,'input exceeds 8000 bytes');text=raw.decode('utf-8')
        ctx={}
        if args.intent:ctx['intent']=args.intent
        if args.focus_bytes:ctx['focus_utf8']=args.focus_bytes
        if args.ab:out=ab_plan(text,ctx,args.ab)
        else:
            plan=make_plan(text,ctx,args.profile)
            out={'plan':plan,'adapter':adapter(plan,args.backend)} if args.backend else plan
        print(json.dumps(out,ensure_ascii=False,indent=2))
    except (ValueError,TypeError,UnicodeError) as e:
        print(json.dumps({'error':str(e),'status':'REJECTED_NO_DISPATCH'},ensure_ascii=False),file=sys.stderr)
        return 2
    return 0
if __name__=='__main__':raise SystemExit(main())

"""Conservative source-context fallback for an audio demo of the text planner.
A standalone extension: this does NOT change the pinned text prototype or repo.
Use broad Russian contrast/action/quantity cues; lexical heuristic, not NLP model.
Only activated in explicit technical/narrative/error/empathy contexts. Never
modifies or invents text, never accents protected tokens."""
import prosody_plan as p
base_choose=p.choose
contrast=('следующ','предыдущ','перв','последн','единственн','главн','важн')
action=('давай','начал','начн','лучше','предлагаю','попробуем','попробуй')
adjective_end=('ый','ий','ая','яя','ое','ее','ые','ие','ого','его','ому','ему','ым','им','ыми','ими','ой','ей','ую','юю','ых','их')
problem_stem=('проблем','ошиб','неполад','сбо','недоступ')
def whole(s,a,b):
 return s[a[1]:b[0]].isspace() and '\n' not in s[a[1]:b[0]]
def content(t):return not t[3] and t[2] not in p.FUNCTION and len(t[2])>2 and t[2] not in ('уже','тоже','очень','только','еще','сразу','просто','пока')
def adj(t):return content(t) and t[2].endswith(adjective_end)
def auto_choose(s,ts,intent):
 known=base_choose(s,ts,intent)
 if known:return known
 if intent not in ('technical','narrative','error','empathy','doubt'):return None
 if len(ts)<4:return None
 # Quantity modifiers select a head, not an adjacent intensifier.
 for i,t in enumerate(ts[:-1]):
    if t[2] in ('целый','целая','целых','ровно') and content(ts[i+1]) and whole(s,t,ts[i+1]) and not t[3]:
      return t[0],ts[i+1][1],'auto:quantity-head'
 # Meaningful contrast without indiscriminate emphasis of every number.
 for i,t in enumerate(ts):
    if t[3]:continue
    k=t[2]
    if any(k.startswith(x) for x in contrast):
      before=i+1
      if before<len(ts) and content(ts[before]) and whole(s,t,ts[before]):
        # A contrast/quantity modifier is intelligible with its head.
        return t[0],ts[before][1],'auto:contextual-contrast-pair'
 if intent=='error':
    for i,t in enumerate(ts):
      if content(t) and any(t[2].startswith(x) for x in problem_stem):
        if i and adj(ts[i-1]) and whole(s,ts[i-1],t):
          return ts[i-1][0],t[1],'auto:qualified-problem'
        return t[0],t[1],'auto:problem'
 if intent in ('narrative','empathy'):
    for i,t in enumerate(ts):
      if t[3] or not any(t[2].startswith(x) for x in action):continue
      # Find first contiguous content pair after an action cue, without
      # crossing punctuation/protected text. Function words may bridge the cue
      # to the lexical head, but cannot become the focus by themselves.
      for j in range(i+1,min(i+5,len(ts))):
        if ts[j][3] or not whole(s,ts[j-1],ts[j]):break
        if not content(ts[j]):continue
        if j+1<len(ts) and content(ts[j+1]) and whole(s,ts[j],ts[j+1]):
          return ts[j][0],ts[j+1][1],'auto:action-object'
        return ts[j][0],ts[j][1],'auto:action-head'
 if intent=='technical':
    # Adjective/head candidate is a weak Russian lexical heuristic, useful
    # only in technical context. Prefer the first qualifying phrase rather
    # than systematically elongating the final word.
    for a,b in zip(ts,ts[1:]):
      if adj(a) and content(b) and not adj(b) and whole(s,a,b):
        return a[0],b[1],'auto:term-collocation'
 return None
def make_plan(s,context=None):
 # Pure plan builder in this dedicated process. Replace only the optional
 # candidate selector; all original byte, cap, protection and adapter checks
 # remain unchanged. No writes into the previous accepted prototype.
 saved=p.choose
 try:
   p.choose=auto_choose
   out=p.make_plan(s,context)
 finally:p.choose=saved
 out['focus_extension']='context-focus-v2-heuristic'
 return out

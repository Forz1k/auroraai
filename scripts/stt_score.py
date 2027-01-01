"""Score public ASR outputs. Basic cleaning is kept separate from numeric normalization."""
import json,re,sys
from pathlib import Path
sys.path.insert(0,'target/stt-input/libs')
from num2words import num2words

def distance(a,b):
    row=list(range(len(b)+1))
    for i,x in enumerate(a,1):
        nextrow=[i]
        for j,y in enumerate(b,1):
            nextrow.append(min(row[j]+1,nextrow[-1]+1,row[j-1]+int(x!=y)))
        row=nextrow
    return row[-1]

def clean(text,norm):
    text=text.lower()
    if norm:
        text=text.replace('ё','е')
        text=re.sub(r'\b(\d{1,2})[./](\d{1,2})[./](\d{4})\b',lambda m:' '.join(m.groups()),text)
        text=re.sub(r'\d+',lambda m:num2words(int(m[0]),lang='ru'),text)
    return ' '.join(re.findall(r'[а-яёa-z0-9]+',text))

def score(rows,norm):
    pairs=[tuple(clean(row[key],norm) for key in ('ref','hyp')) for row in rows]
    def rate(items):
        return round(sum(distance(a,b) for a,b in items)/sum(len(a) for a,b in items),5)
    return {'wer':rate([(a.split(),b.split()) for a,b in pairs]),'cer':rate(pairs)}

def main():
    root=Path('target/stt-v2')
    results={}
    for file in sorted(root.glob('*.jsonl')):
        rows=[json.loads(line) for line in file.read_text(encoding='utf8').splitlines()]
        if not rows: continue
        duration=sum(r['audio_s'] for r in rows)
        results[file.stem]=dict(count=len(rows),female=sum(r['gender']=='FEMALE' for r in rows),duration_s=round(duration,2),load_s=round(rows[0]['load_s'],3),rtf=round(sum(r['inference_s'] for r in rows)/duration,4),basic=score(rows,False),normalized=score(rows,True),literal={'wer':sum(distance(r['ref'].split(),r['hyp'].split()) for r in rows)/sum(len(r['ref'].split()) for r in rows),'cer':sum(distance(r['ref'],r['hyp']) for r in rows)/sum(len(r['ref']) for r in rows)})
    report=json.dumps(results,indent=2)
    print(report)
    (root/'scores.json').write_text(report,encoding='utf8')

if __name__=="__main__":main()

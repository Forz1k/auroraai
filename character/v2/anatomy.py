import numpy as np, json, gzip, re
from pathlib import Path
src=Path('source')
def obj(text):
 v=[];uv=[];groups={};group='default'
 for l in text.splitlines():
  if l.startswith('v '):v.append(list(map(float,l.split()[1:4])))
  if l.startswith('vt '):uv.append(tuple(map(float,l.split()[1:3])))
  if l.startswith('g '):group=l[2:].strip()
  if l.startswith('f '):
   groups.setdefault(group,[]).append([tuple(int(i)-1 for i in item.split('/')[:2]) for item in l.split()[1:]])
 return np.array(v),uv,groups
raw,uv,groups=obj((src/'base.obj').read_text())
def ids(name):return sorted({i for face in groups[name] for i,t in face})
body=ids('body')
def sculpt(custom=True):
 p=raw.copy()
 def apply(target,w):
  data=np.loadtxt(gzip.open(src/(target+'.target.gz')))
  p[data[:,0].astype(int)]+=data[:,1:]*w
 apply('caucasian-female-young',.69);apply('asian-female-young',.31)
 if custom:
  for key,w in {'head-oval':.25,'head-triangular':.18,'chin-width-decr':.4,'chin-height-decr':.18,'chin-triangle':.16,'nose-scale-horiz-decr':.32,'nose-scale-depth-decr':.15,'nose-scale-vert-decr':.1,'mouth-lowerlip-height-incr':.16,'mouth-upperlip-height-incr':.18,'mouth-scale-horiz-decr':.10,'female-young-averagemuscle-averageweight-idealproportions':.45,'female-young-averagemuscle-averageweight-averagecup-maxfirmness':.36}.items():apply(key,w)
  for side in 'lr':
   for k,w in [('scale-incr',.58),('height2-incr',.21),('corner1-up',.12)]:apply(side+'-eye-'+k,w)
 return p
p=sculpt()
def transform(v):return (v-[0,p[body,1].min(),0])[:,[0,2,1]]*[1,-1,1]*1.68/np.ptp(p[body,1])
verts=transform(p)
def joint(name):return verts[ids(name)].mean(axis=0)
skin=json.load(open(src/'weights.game_engine.json'))['weights']
rig=json.load(open(src/'rig.game_engine.json'))
import zipfile
core=zipfile.ZipFile('core.zip')
def fitted(name):
 path=next(n for n in core.namelist() if n.endswith('/'+name+'.mhclo'))
 text=core.read(path).decode()
 original,st,g=obj(core.read(path[:-5]+'obj').decode())
 scale=np.ones(3)
 for axis,i,j,d in re.findall(r'([xyz])_scale (\d+) (\d+) ([\d.]+)',text):
  k='xyz'.index(axis);scale[k]=abs((p[int(i)]-p[int(j)])[k])/float(d)
 coords=[]
 for l in text.split('verts 0',1)[1].splitlines():
  l=l.strip()
  if not l or not l[0].isdigit():continue
  a=l.split()
  if len(a)==1:coords.append(p[int(a[0])])
  elif len(a)==9:coords.append(np.array(a[3:6],float)@p[np.array(a[:3],int)]+np.array(a[6:9],float)*scale)
  if len(coords)==len(original):break
 assert len(coords)==len(original),(name,len(coords),len(original))
 faces=sum(g.values(),[])
 if name=='high-poly':faces=[f for f in faces if not all(st[j][0]>.85 and st[j][1]<.15 for i,j in f)]
 return transform(np.array(coords)),st,faces


"""Aurora study. Centimetres, front -Y. Build with Blender Python."""
import bpy as b, json, hashlib
from math import *
from mathutils import Vector
from pathlib import Path
b.ops.wm.read_factory_settings(use_empty=True)
sc=b.context.scene
sc.render.fps=30
def vec(p):return Vector(p)*.01
def mat(name,h,rough=.52,metal=0,emit=0):
 m=b.data.materials.new(name);m.use_nodes=True
 c=tuple((x/255)**2.2 for x in bytes.fromhex(h))+(1,)
 m.diffuse_color=c
 bs=m.node_tree.nodes.get('Principled BSDF').inputs
 for k,v in [('Base Color',c),('Roughness',rough),('Metallic',metal),('Emission Color',c),('Emission Strength',emit)]:bs[k].default_value=v
 return m
skin=mat('Porcelain','f1b6ab',.66)
coat=mat('Graphite','242333')
lapel=mat('Satin','383448',.34)
boot=mat('Leather','191824',.3)
silver=mat('Silver','C9CFDD',.23,.77)
silk=mat('Hosiery','634957')
band=mat('Ribbon','332733')
violet=mat('Lavender','9C80EA',.32,0,2)
ice=mat('Pearl','F4F4FA',.21)
iris=mat('Iris','488994',.29)
aqua=mat('Reflex','64DFD4',.33)
ink=mat('Liner','241726')
lip=mat('Rose','bd5267')
shine=mat('Gloss','f48792',.32)
hair=[mat('Moonlight'+str(i),v,.39) for i,v in enumerate(['a79bbf','bfb3d2','cfc3db','9585af','dfd4e9'])]
arm=b.data.armatures.new('Aurora')
rig=b.data.objects.new('Aurora',arm);sc.collection.objects.link(rig)
b.context.view_layer.objects.active=rig;rig.select_set(True)
b.ops.object.mode_set(mode='EDIT')
def bone(name,parent,p,q):
 t=arm.edit_bones.new(name);t.head=vec(p);t.tail=vec(q)
 if parent:t.parent=arm.edit_bones[parent]
bone('root',None,(0,0,0),(0,0,10))
parent='root'
for name,z,h in [('hips',85,96),('spine',96,112),('chest',112,137),('neck',137,148),('head',148,166)]:
 bone(name,parent,(0,0,z),(0,0,h));parent=name
sides=[(-1,'R'),(1,'L')]
for s,k in sides:
 bone('shoulder'+k,'chest',(s*5,0,136),(s*17,0,135))
 bone('arm'+k,'shoulder'+k,(s*17,0,135),(s*22,0,107))
 bone('elbow'+k,'arm'+k,(s*22,0,107),(s*24,-2,83))
 bone('hand'+k,'elbow'+k,(s*24,-2,83),(s*24,-2,75))
 for j in range(5):
  x=s*(21.6+j*1.14);z=78 if j==0 else 75
  bone(k+str(j),'hand'+k,(x,-2,z),(x,-2,z-4))
  bone(k+str(j)+'tip',k+str(j),(x,-2,z-4),(x,-2,z-7))
 bone('thigh'+k,'hips',(s*9,0,88),(s*8,-1,50))
 bone('shin'+k,'thigh'+k,(s*8,-1,50),(s*8,0,11))
 bone('foot'+k,'shin'+k,(s*8,0,11),(s*8,-13,4))
 bone('toe'+k,'foot'+k,(s*8,-13,4),(s*8,-18,4))
 bone('locks'+k,'head',(s*10,3,150),(s*14,8,121))
 bone('hem'+k,'hips',(s*9,0,100),(s*15,0,76))
b.ops.object.mode_set(mode='OBJECT')
def grid(name,m,bn,rows,closed=True,keys=None):
 n=len(rows[0]);v=sum(rows,[]);f=[]
 for j in range(len(rows)-1):
  for i in range(n if closed else n-1):
   a=j*n+i;c=j*n+(i+1)%n;f.append((a,c,c+n,a+n))
 if closed:f.extend([list(reversed(range(n))),list(range(len(v)-n,len(v)))])
 mesh=b.data.meshes.new(name);mesh.from_pydata([vec(p) for p in v],[],f);mesh.materials.append(m)
 if name=='Face':
  colors=mesh.color_attributes.new(name='Tint',type='FLOAT_COLOR',domain='POINT')
  for i,(x,y,z) in enumerate(v):
   blush=exp(-((abs(x)-5)/2.4)**2-((z-152.7)/1.35)**2) if y<0 else 0
   shade=exp(-((abs(x)-4)/2.9)**2-((z-155.6)/1.1)**2) if y<0 else 0
   colors.data[i].color=(1-.31*shade,1-.38*blush-.53*shade,1-.16*blush-.33*shade,1)
  mesh.color_attributes.active_color=colors
 obj=b.data.objects.new(name,mesh);sc.collection.objects.link(obj)
 for face in mesh.polygons:face.use_smooth=len(face.vertices)==4
 uv=mesh.uv_layers.new()
 for loop in mesh.loops:
  i=loop.vertex_index;uv.data[loop.index].uv=(i%n/(n-1),i//n/(len(rows)-1))
 groups={}
 for i,(x,y,z) in enumerate(v):
  weights=bn(x,y,z) if callable(bn) else {bn:1}
  for label,w in weights.items():
   if w<=0:continue
   if label not in groups:groups[label]=obj.vertex_groups.new(name=label)
   groups[label].add([i],w,'REPLACE')
 obj.parent=rig;obj.modifiers.new('Skin','ARMATURE').object=rig
 if keys:
  obj.shape_key_add(name='Basis')
  for key,fn in keys.items():
   sh=obj.shape_key_add(name=key)
   for i,p in enumerate(v):sh.data[i].co=vec(fn(*p))
 return obj
def mix(a,c,t):
 t=max(0,min(1,t));return {a:1-t,c:t}
def loft(name,m,bn,sections,n=24,warp=lambda x,y,z,t:(x,y,z),keys=None):
 return grid(name,m,bn,[[warp(x+rx*sin(t),y-ry*cos(t),z,t) for t in [2*pi*i/n for i in range(n)]] for z,rx,ry,x,y in sections],keys=keys)
def oval(name,m,bn,x,y,z,w,d,h,n=16,keys=None):
 return loft(name,m,bn,[(z+h*sin(t),w*cos(t),d*cos(t),x,y) for t in [-1.559+i*3.118/10 for i in range(11)]],n,keys=keys)
def line(name,m,bn,points,n=8):
 rows=[]
 for i,(x,y,z,r) in enumerate(points):
  direction=Vector(points[min(i+1,len(points)-1)][:3])-Vector(points[max(i-1,0)][:3])
  u=direction.cross(Vector((0,1,0))).normalized();w=direction.normalized().cross(u)
  rows.append([tuple(Vector((x,y,z))+r*(cos(t)*u+sin(t)*w)) for t in [2*pi*j/n for j in range(n)]])
 return grid(name,m,bn,rows)
def logo(bn,x,y,z,r):
 line('Delta',violet,bn,[(x-r,y,z-r,.13*r),(x,y,z+r,.15*r),(x+r,y,z-r,.13*r),(x,y,z-.48*r,.06*r)])
def torso(x,y,z):return mix('hips','spine',(z-93)/8) if z<105 else mix('spine','chest',(z-106)/12)
loft('Neck',skin,'neck',[(133,8,7,0,0),(139,5.2,5,0,0),(145,4.4,4.6,0,0),(152,5,5,0,0)])
loft('Choker',boot,'neck',[(141,5,5.14,0,0),(143.3,4.87,4.95,0,0)])
logo('neck',0,-5.24,142.1,.94)
# fitted bodice and open collar
sections=[(89,18,12,0,0),(98,15,10.6,0,0),(105,12.6,9,0,0),(110,13,9.5,0,0),(117,15,11.2,0,-1),(124,16.3,13,0,-1.7),(129,16.8,12,0,-1),(134,18,9.5,0,0),(137,17,7.8,0,0),(139,6,6,0,0)]
loft('Body',skin,torso,[(z,w-.46,d-.46,x,y) for z,w,d,x,y in sections[3:]],48)
for s,k in sides:
 rows=[];trim=[]
 for z,w,d,x,y in sections:
  angle=max(0,(z-115)*.023)
  rows.append([(s*w*sin(t),y-d*cos(t),z) for t in [angle+(pi-angle)*i/32 for i in range(33)]])
  if z>=110:trim.append([rows[-1][0],(s*w*sin(angle+.14),y-d*cos(angle+.14)-.55,z),(s*w*sin(angle+(.41 if z<134 else .31)),y-d*cos(angle+.31),z)])
 grid('Tailored '+k,coat,torso,rows,False)
 grid('Lapel '+k,lapel,torso,trim,False)
 line('Piping',violet,torso,[(x,y-.16,z,.105) for x,y,z in [a[0] for a in trim]])
 line('Dart',lapel,torso,[(s*w*.61,y-d*.8,z,.105) for z,w,d,x,y in sections[1:-1]])
 for z in [108,111,114]:oval('Hook',silver,torso,0,-(9.7+(z-108)*.39),z,.32,.2,.32,10)
loft('Belt',boot,torso,[(102,14,10,0,0),(106,13.4,9.8,0,0)])
line('Buckle',silver,torso,[(x,-10.18,z,.24) for x,z in [(-2,102),(2,102),(2,106),(-2,106),(-2,102)]])
def pleat(x,y,z,t):
 a=1+(.043*sin(20*t)+.014*sin(40*t))*max(0,(101-z)/24)
 return (x*a,y*a,z+.29*cos(20*t))
def skirt(x,y,z):return mix('hips','hemL' if x>0 else 'hemR',(98-z)/26)
loft('Pleats',coat,skirt,[(76,22,16,0,0),(80,21.6,15.8,0,0),(92,19.5,13.8,0,0),(102.4,13.8,9.8,0,0)],160,pleat)
loft('Hem light',violet,skirt,[(77,22.1,16.18,0,0),(77.35,22.1,16.18,0,0)],160,pleat)

for s,k in sides:
 def leg(x,y,z):return mix('shin'+k,'thigh'+k,(z-46)/8)
 def sleeve(x,y,z):return mix('elbow'+k,'arm'+k,(z-102)/10)
 def part(name,m,bn,arr):loft(name+k,m,bn,[(z,w,d,s*x,y) for z,w,d,x,y in arr],20)
 part('Thigh',skin,leg,[(66,7.3,8.2,8.7,0),(75,8.2,9,9,0),(87,8.8,10,9,0)])
 part('Stocking',silk,leg,[(10,3.2,4,8,0),(19,3.5,4,8,0),(32,5.3,6,8,1),(39,5.4,6,8,1),(47,4.7,5,8,-.4),(51,5,5.6,8,-1),(57,5.8,6.6,8.3,0),(67,7.6,8.5,8.7,0),(69,7.8,8.7,8.8,0)])
 part('Garter',band,leg,[(66,7.7,8.6,8.7,0),(69.6,7.94,8.95,8.8,0)])
 part('Ankle',boot,'foot'+k,[(2,4.53,7,8,-11),(4,4.8,11.6,8,-6.8),(9,4.4,7.6,8,-2),(12,4,5.5,8,0),(19,4.5,5.1,8,0),(21,4.7,5.2,8,0)])
 part('Sole',band,'foot'+k,[(0,4.6,7.6,8,-11),(2.6,4.7,7.7,8,-11)])
 part('Heel',boot,'foot'+k,[(0,1.35,1.5,8,2.4),(7,3.4,3.2,8,1.6)])
 part('Strap',lapel,'foot'+k,[(16,4.68,5.32,8,0),(18,4.7,5.4,8,0)])
 for z in [10,12,14,16]:line('Lace',silver,'foot'+k,[(s*8-2,-5.5,z,.11),(s*8,-6,z+.35,.1),(s*8+2,-5.5,z,.11)])
 part('Sleeve',coat,sleeve,[(82,3.9,4,24,-2),(90,3.5,4,24,-1),(104,4.5,5,22,0),(108,4,4.8,22,0),(123,5,5.6,19,0),(133,5.4,6.1,17,0),(137,4,5,16,0),(138.1,2.4,3,15,0)])
 part('Cuff',lapel,sleeve,[(82,4.17,4.13,24,-2),(87,4,4.22,24,-1.7)])
 part('Cuff light',violet,sleeve,[(86.4,4.1,4.3,24,-1.8),(86.75,4.1,4.3,24,-1.8)])
 logo('arm'+k,19*s,-5.86,125,1.5)
 oval('Palm',skin,'hand'+k,24*s,-2,79,2.96,1.76,5.54)
 for j,h in enumerate([5,7.1,7.7,7.2,5.85]):
  x=s*(21.6+j*1.14);z=78 if j==0 else 75.7
  loft('Finger',skin,lambda x,y,z1:mix(k+str(j),k+str(j)+'tip',(z-z1-3)/2),[(z-h*t,r,r,x+s*(j-2)*.34*t,-2-t*t*(2 if j==0 else .7)) for t,r in [(1,.18),(.95,.45),(.55,.53),(0,.68)]],10)
# Face contour with nose bridge, cheeks and philtrum
profile=[(145.5,1.2,2,-5.4),(146.4,3.25,4.8,-3.3),(148.3,5.44,6.7,-1.62),(150.5,6.91,8.2,-.25),(153.5,8.65,9,.2),(156,8.92,9.43,.5),(159,9.02,9.6,.6),(162,8.54,8.86,.75),(165,6.9,7.3,.8),(166.9,3.7,4,.9),(167.4,.15,.2,.9)]
def section(z):
 for a,c in zip(profile,profile[1:]):
  if z<=c[0]:return [i+(j-i)*(z-a[0])/(c[0]-a[0]) for i,j in zip(a,c)]
 return profile[-1]
def front(x,z):
 _,w,d,y=section(z)
 return y-d*sqrt(max(0,1-(x/w)**2))-1.37*exp(-(x/1.03)**2-((z-151.85)/.92)**2)-.82*exp(-(x/.85)**2-((z-153.4)/2.22)**2)-.31*exp(-(x/2.5)**2-((z-149.7)/1.2)**2)
loft('Face',skin,'head',[(*section(145.5+i*21.9/70)[:3],0,section(145.5+i*21.9/70)[3]) for i in range(71)],96,lambda x,y,z,t:(x,front(x,z) if cos(t)>0 else y,z))
for s,k in sides:
 oval('Ear',skin,'head',8.62*s,.32,153,1.26,1.74,2.85)
 def lid(x):return 154.68+.21*(abs(x)-3.65)
 blink={'blink'+k:lambda x,y,z:(x,y+.01,lid(x)+.035*(z-lid(x))),'wide':lambda x,y,z:(x,y,z+.23*(z-lid(x)))}
 def patch(name,m,fn,height,offset,keys):
  rows=[]
  for a in [0,.5,1]:
   row=[]
   for i in range(29):
    t=i/14-1;x=s*(3.74+2.35*t);z=fn(t,x)+a*height(t)
    row.append((x,front(x,z)-offset,z))
   rows.append(row)
  grid(name+k,m,'head',rows,False,keys)
 def top(t,x):return lid(x)+1.01*(1-t*t)
 patch('Sclera',ice,lambda t,x:lid(x)-.68*(1-t*t),lambda t:1.69*(1-t*t)+.002,.115,blink)
 for name,m,r,off,dx,dz in [('Limbus',ink,.86,.18,0,.15),('Iris',iris,.78,.21,0,.15),('Light',aqua,.46,.24,0,-.07),('Pupil',ink,.5,.28,0,.23),('Glint',ice,.21,.33,-.32,.52),('Spark',ice,.085,.33,.32,-.22)]:
  rows=[]
  for j in range(13):
   a=(j-6)/6;row=[]
   for i in range(13):
    x=3.65*s+dx+r*(i-6)/6*sqrt(max(.001,1-a*a));z=lid(x)+dz+a*r
    row.append((x,front(x,z)-off,z))
   rows.append(row)
  grid(name+k,m,'head',rows,False,{**blink,'look':lambda x,y,z:(x+.64,y+.64*x/9,z)})
 patch('Lashes',ink,top,lambda t:.07+.22*(1-t*t)+.12*t,.39,{'blink'+k:lambda x,y,z:(x,y,lid(x)+z-top((abs(x)-3.74)/2.35,x)),'wide':lambda x,y,z:(x,y,z+.23*(z-lid(x)))})
 for j in range(4):
  x=5.17+.27*j
  z=top((x-3.74)/2.35,x)
  grid('Wing',ink,'head',[[ (s*(x+d),front(x,z)-.48,z+h) for d,h in row] for row in [[(0,0),(.14,-.07)],[(.58,.43),(.6,.42)]]],False,{'blink'+k:lambda xx,y,zz:(xx,y,lid(xx)+(zz-z)),'wide':lambda xx,y,zz:(xx,y,zz+.23*(z-lid(xx)))})
 patch('Brow',band,lambda t,x:156.94+.56*(1-t*t)+.09*t,lambda t:.28-.18*t-.08*t*t,.18,{'raise'+k:lambda x,y,z:(x,y,z+1),'frown':lambda x,y,z:(x,y,z+.29*(abs(x)-5))})
 oval('Nostril',band,'head',s*.59,front(.59,151.37)-.03,151.37,.22,.07,.07,10)
for j,m in enumerate([shine,ink,lip]):
 rows=[]
 for a in [0,.5,1]:
  row=[]
  for i in range(33):
   t=i/16-1;x=t*2.15;q=1-t*t
   z=149.52+.13*t*t+q*([-.46,-.08,.065][j]+[.38,.145,.32+.1*cos(t*8+pi)][j]*a)
   row.append((x,front(x,z)-.13-.19*q,z))
  rows.append(row)
 grid('Lips'+str(j),m,'head',rows,False,{'smile':lambda x,y,z:(x*1.14,y,z+.53*(x/2.15)**2),'sad':lambda x,y,z:(x,y,z-.56*(x/2.15)**2),'jaw':lambda x,y,z:(x,y-.08,z-(1-(x/2.15)**2)*([1,max(0,(149.585+.065*(x/2.15)**2-z)/.145),0][j])),'round':lambda x,y,z:(x*.53,y-.26,z)})
oval('Comms',boot,'head',9.55,-.85,153,1.42,2,2.51)
line('Comms LED',violet,'head',[(9.1,-3.1,151.96,.21),(10.2,-2.94,153.6,.23),(10.28,-2.8,154.3,.16)])

# Locks follow tapered splines with an elliptical cross section.
def lock(points,m,bn,width,depth):
 rows=[];p=[Vector(x) for x in [points[0],*points,points[-1]]]
 for i in range(len(points)-1):
  a,c,d,e=p[i:i+4]
  for j in range(5):
   t=j/5;u=(i+t)/(len(points)-1)
   center=.5*(2*c+(-a+d)*t+(2*a-5*c+4*d-e)*t*t+(-a+3*c-3*d+e)*t**3)
   tangent=(-a+d+2*(2*a-5*c+4*d-e)*t+3*(-a+3*c-3*d+e)*t*t).normalized()
   side=tangent.cross(Vector((0,1,0))).normalized()
   normal=tangent.cross(side)
   r=min(1,.26+u*5,(1-u)*3.2)
   rows.append([tuple(center+r*(width*cos(v)*side+depth*sin(v)*normal)) for v in [2*pi*k/10 for k in range(10)]])
 grid('Tress',m,bn,rows)
oval('Crown',hair[0],'head',0,1.8,158.95,9.81,9.89,8.85,36)
for s,k in sides:
 def hairweight(x,y,z):return mix('head','locks'+k,(149-z)/23)
 for j in range(9):
  a=j/8
  pts=[(.25*s,1,167.3),(s*(7-5*a),5+a*3,165),(s*(10.3-9*a),2+10*a,156)]
  for i in range(8):
   pts.append((s*((12+min(i,2)*2)*(1-a)+1.85*sin(i*1.72+j*.47)),6+6*a+min(4,i*2)+1.5*cos(i*1.6+j),148-i*(5.6+.97*a)-2*sin(j)))
  lock(pts,hair[[1,2,0,1,3][j%5]],hairweight,2.22,1.66)
 for j in range(4):
  a=j/3
  pts=[(-1.25,0,166.4),(-1+s*2,-6.8,166.35),(-1+s*(3.25+2*a),-9.1,163.7),(-.6+s*(5.2+2*a),-9.14,160.2),(s*(7.95+a),-7.6,156.4),(s*(9.6+a),-6.3,151),(s*(8.4+a),-7,146),(s*10.1,-9,141),(s*11.6,-11.8,137)]
  if j==0:pts=pts[:5]+[(s*7.9,-8,152)]
  lock(pts,hair[[1,0,2,1][j]],hairweight,.36+j*.29,.56)
  lock([(x+.34*s,y-.49,z+.1) for x,y,z in pts],hair[4],hairweight,.055,.05)
 for j in range(6):
  a=j/5
  pts=[(-1,-3+6*a,166.4),(s*(3+2*a),-6+6*a,166.75),(s*(6.4+2*a),-7.5+5*a,162.6),(s*(8.4+2.6*a),-6+5*a,158),(s*(10.6+1*a),-4.8+5*a,152),(s*10,-3+5*a,146),(s*(11+2*a),-8+14*a,140),(s*(14+2*a),-11+18*a,134),(s*(12+5*a),-13+22*a,126),(s*(14+a),-10+20*a,120+4*a)]
  if j==0:pts=pts[:6]+[(s*8.6,-6.8,142)]
  lock(pts,hair[[2,1,0,2,1,3][j]],hairweight,1.48 if j else .78,1.08)
  if j in (0,1,3):lock([(x+.48*s,y-1.08,z) for x,y,z in pts],hair[4],hairweight,.135,.11)
# Actions are sampled in pose-local Euler angles in degrees, stored as quaternions.
clips={}
def action(name,seconds,frames,loop=False):
 rig.animation_data_create();act=b.data.actions.new(name);act.use_fake_user=True
 rig.animation_data.action=act
 channels=sorted(set().union(*(f.keys() for f in frames)))
 for pb in rig.pose.bones:pb.rotation_quaternion.identity()
 from mathutils import Euler
 for i,f in enumerate(frames):
  for key in channels:
   pb=rig.pose.bones[key];pb.rotation_quaternion=Euler(tuple(radians(v) for v in f.get(key,(0,0,0)))).to_quaternion()
   pb.keyframe_insert('rotation_quaternion',frame=round(30*seconds*i/(len(frames)-1)))
 clips[name]=dict(seconds=seconds,loop=loop,bones=channels,blend=.32,priority=1 if loop else 2)
def gesture(name,d,*frames):action(name,d,[{},*frames,{}])
action('idle_breathing',4,[{},dict(chest=(-1,0,0),head=(.5,0,-1)),dict(chest=(-2,0,0),head=(1,1,-1.5),locksL=(2,0,1),locksR=(2,0,1)),dict(chest=(-.8,0,0),head=(.3,.5,-.4)),{}],True)
gesture('listen_nod',1.6,dict(head=(-4,0,0)),dict(head=(13,0,0),neck=(4,0,0)),dict(head=(-2,0,0)))
gesture('listen_head_tilt',3,dict(head=(2,-6,9)),dict(head=(4,-9,12),chest=(4,0,1)),dict(head=(1,-4,8)))
gesture('gesture_disagree',2,dict(head=(0,15,0)),dict(head=(0,-16,0)),dict(head=(0,10,0)),dict(head=(0,-6,0)))
gesture('idle_look_around',5,dict(head=(1,23,0),chest=(0,5,0)),dict(head=(3,14,0)),dict(head=(-1,-22,2),chest=(0,-5,0)),dict(head=(2,-14,0)))
gesture('think_short',3,dict(head=(-7,13,6)),dict(head=(-10,18,8),chest=(-2,0,0)),dict(head=(-4,11,5)))
gesture('reaction_concern',3,dict(head=(6,0,-4),chest=(3,0,0)),dict(head=(10,-6,-5),chest=(4,0,0)))
gesture('reaction_success',2,dict(chest=(4,0,0)),dict(chest=(-4,0,0),head=(-6,0,3)),dict(head=(5,0,0)))
gesture('gesture_shrug',2,dict(shoulderL=(0,0,9),shoulderR=(0,0,-9),head=(0,0,6)),dict(shoulderL=(0,0,7),shoulderR=(0,0,-7),head=(0,0,9)))
gesture('greet_wave',3,dict(armL=(-20,0,24),elbowL=(-60,0,0)),*[dict(armL=(-30,0,42),elbowL=(-123,0,-15),handL=(0,0,v),head=(0,0,-5)) for v in [-17,20,-18,16,-10]],dict(armL=(-20,0,24),elbowL=(-60,0,0)))
gesture('speak_explain',3,dict(armR=(-14,0,-13),elbowR=(-57,0,0)),dict(armR=(-26,0,-19),elbowR=(-70,0,0),handR=(-12,0,-12),chest=(0,-6,0)),dict(armR=(-14,0,-13),elbowR=(-42,0,0)))
for s,k in sides:gesture('gesture_point_'+('left' if s<0 else 'right'),2.4,{'arm'+k:(-20,0,33*s)},{'arm'+k:(-14,0,75*s),'head':(0,20*s,0),**{k+str(j):(-57,0,0) for j in (2,3,4)}},{'arm'+k:(-10,0,59*s),'head':(0,15*s,0)})
rig.animation_data.action=None
for pb in rig.pose.bones:pb.rotation_quaternion.identity()
sc.frame_start=0;sc.frame_end=150
b.ops.wm.save_as_mainfile(filepath=str(Path('Aurora_Character_V1.blend').resolve()))
b.ops.export_scene.gltf(filepath=str(Path('Aurora.glb').resolve()),export_format='GLB',export_animation_mode='ACTIONS',export_force_sampling=True,export_morph=True,export_optimize_animation_size=True)
Path('clips.json').write_text(json.dumps(clips,indent=2))


# Blender exports identity armature parents. Flatten only those nodes, keeping bind matrices.
import struct
out=Path('Aurora.glb')
raw=out.read_bytes()
end=20+int.from_bytes(raw[12:16],'little')
doc=json.loads(raw[20:end])
for material in doc['materials']:material['doubleSided']=True
roots=doc['scenes'][0]['nodes']
for i in list(roots):
 node=doc['nodes'][i]
 if any(key in node for key in ['rotation','translation','scale','matrix']):continue
 for j in list(node.get('children',[])):
  if 'skin' in doc['nodes'][j]:
   node['children'].remove(j);roots.append(j)
body=json.dumps(doc,separators=(',',':')).encode()
body+=b' '*(-len(body)%4)
out.write_bytes(raw[:8]+struct.pack('<II',20+len(body)+len(raw)-end,len(body))+b'JSON'+body+raw[end:])

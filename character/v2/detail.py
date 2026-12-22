# Layered hair cards, central part, temple waves and loose strands.
random.seed(26)
fiber=material('Silver ash','b6aecf',.42)
def strands():
 coords=[];st=[];faces=[];shades=[]
 def ribbon(points,width,phase,turn,tone,thin=False):
  P=[Vector(q) for q in [points[0],*points,points[-1]]]
  n=3 if thin else 9
  last=None
  for i in range(len(points)-1):
   a,c,d,e=P[i:i+4]
   for j in range(6):
    t=j/6;u=(i+t)/(len(points)-1)
    center=.5*(2*c+(-a+d)*t+(2*a-5*c+4*d-e)*t*t+(-a+3*c-3*d+e)*t**3)
    r=width*min(1,.27+5*u,3.8*(1-u)**1.25)
    ang=turn+.42*sin(u*10+phase)
    tangent=(-a+d+(2*a-5*c+4*d-e)*2*t+(-a+3*c-3*d+e)*3*t*t).normalized()
    normal=Vector((center.x,(center.y+.045),max(0,center.z-1.566))).normalized()
    lateral=tangent.cross(normal).normalized()
    if lateral.length<.05:lateral=Vector((1,0,0))
    if u>.38:
     target=Vector((cos(ang),sin(ang),0))
     if lateral.dot(target)<0:target=-target
     lateral=lateral.lerp(target,min(1,(u-.38)*6)).normalized()
    start=len(coords)
    for k in range(n):
     h=k/(n-1)*2-1
     q=center+(lateral*h+normal*.29*(1-h*h))*r
     coords.append(tuple(q));st.append((k/(n-1),u))
     val=tone*(.74+.26*(1-h*h)+.07*sin(k*2.7+phase))*(.92+.08*sin(phase+u*24))
     shades.append((val*.96,val*.93,val))
     if k and last is not None:faces.append([(l,l) for l in [last+k-1,last+k,start+k,start+k-1]])
    last=start
 for sign in [-1,1]:
  for j in range(16):
   a=j/15
   pts=[(-.007,-.123+.132*a,1.649+.024*sin(a*3.1)),(.03*sign,-.127+.14*a,1.666+.014*sin(a*pi)),(.067*sign,-.126+.136*a,1.639+.025*a),(.085*sign,-.108+.125*a,1.574+.018*a),(.097*sign,-.092+.125*a,1.528),(.082*sign,-.086+.146*a,1.474),(.109*sign,-.115+.19*a,1.412),(.143*sign,-.142+.252*a,1.349),(.117*sign,-.166+.289*a,1.27),(.153*sign,-.154+.27*a,1.19),(.144*sign,-.127+.246*a,1.115)]
   if j>4 and j<13:
    for l in range(6,len(pts)):
     x,y,z=pts[l];pts[l]=(x,.095+.02*cos(j+l),z)
   if j in [0,1,2]:pts=pts[:7+j]
   pts=[(x+.009*sin(l*1.6+j*2)*min(1,l/3),y+.008*cos(l+j),z+.009*sin(l+2*j+sign)) for l,(x,y,z) in enumerate(pts)]
   ribbon(pts,.017+.003*sin(j),j,.5*sign,.58+.38*random.random())
   for j2 in range(5):
    off=random.uniform(-.015,.015)
    ribbon([(x+off+.003*sin(l+j2),y-.009,z+.002) for l,(x,y,z) in enumerate(pts)],random.uniform(.00013,.00059),j2,0,.9+random.random()*.38,True)
  for j in range(9):
   t=j/8
   ribbon([(-.007,-.131+.055*t,1.637+.038*t),(.011*sign-.005,-.148+.065*t,1.65+.036*t),(.031*sign,-.143+.056*t,1.636+.038*t),(.053*sign,-.133+.046*t,1.612+.047*t),(.073*sign,-.118+.032*t,1.595+.026*t),(.081*sign,-.101+.02*t,1.56)],.0065+.003*t,t,.4,.73+.14*t)
  for j in range(10):
   v=j/9
   lock=[(-.008,-.118+.083*v,1.643+.04*v),(-.003+.013*sign,-.132+.081*v,1.651+.034*v),(.034*sign,-.141+.079*v,1.645+.038*v),(.058*sign,-.135+.073*v,1.62+.043*v),(.078*sign,-.116+.066*v,1.583+.032*v),(.088*sign,-.089+.053*v,1.525+.012*v),(.08*sign,-.089+.032*v,1.49),(.108*sign,-.096+.049*v,1.435)]
   ribbon(lock,.010+j*.00035,j,.55*sign,.68+.23*random.random())
   for l in range(3):ribbon([(x,y-.002,z+.001*l) for x,y,z in lock],.00032,j,0,1.18,True)
  for j in range(6):
   a=j/6
   pts=[(-.008,-.129,1.646),(.016*sign,-.145+.01*a,1.641+.009*a),(.035*sign,-.16+.012*a,1.61+.018*a),(.061*sign,-.148+.009*a,1.578+.018*a),(.078*sign,-.116,1.547+.017*a),(.071*sign,-.108,1.498+.014*a),(.092*sign,-.113,1.46+.012*a)]
   ribbon(pts,.003+j*.0017,j,.24*sign,.85+.15*sin(j))
  for j in range(9):
   t=j/8
   pts=[(-.008,.01,1.678),(.049*sign*t,.051,1.646),(.083*sign*t,.064-.035*t,1.538)]
   for l in range(9):
    pts.append((sign*(.155*t+.023*sin(j+1.4*l)),.089+.026*cos(l*1.4+j)+.024*sin(j*4),1.457-.061*l+.022*cos(l+j)))
   ribbon(pts,.025,j,pi,.7+random.random()*.35)
 o=mesh('Waves','Hair',coords,st,faces,fiber,hairbind)
 col=o.data.color_attributes.new(name='Fiber',type='FLOAT_COLOR',domain='POINT')
 for i,c in enumerate(shades):col.data[i].color=(*c,1)
 o.data.color_attributes.active_color=col
strands()
shell('Roots','Hair','body',fiber,lambda x,y,z:z>1.658-max(0,y+.136)*.89 and z>1.468 and (y>-.09 or z>1.65),.004,1,'head')
def tube(name,section,m,paths,bind=None):
 coords=[];uvs=[];faces=[]
 for pts,r in paths:
  ps=[Vector(v) for v in pts]
  for i,v in enumerate(ps):
   tangent=(ps[min(i+1,len(ps)-1)]-ps[max(i-1,0)]).normalized()
   u=tangent.cross(Vector((0,1,0)))
   if u.length<.05:u=tangent.cross(Vector((0,0,1)))
   u.normalize();w=tangent.cross(u)
   for k in range(8):
    a=pi*k/4;coords.append(tuple(v+r*(u*cos(a)+w*sin(a))));uvs.append((k/7,i/(len(ps)-1)))
    if i:
     end=len(coords)-1;prev=end-1 if k else end+7
     faces.append([(l,l) for l in (prev-8,end-8,end,prev)])
 return mesh(name,section,coords,uvs,faces,m,bind)
def band(name,section,m,x,y,z,w,d,h,bind=None):
 return fabric(name,section,m,[[(x+w*sin(a*pi/36),y-d*cos(a*pi/36),z+t*h) for a in range(72)] for t in [-.5,.5]],bind,True)
band('Choker','Extras',graphite,0,-.026,1.438,.052,.059,.024,'neck_01')
tube('A','Extras',violet,[([(-.009,-.085,1.431),(0,-.086,1.447),(.009,-.085,1.431),(.001,-.086,1.435)],.00125)],'neck_01')
tube('Headset','Extras',graphite,[([(.083,-.049,1.526),(.087,-.044,1.537),(.086,-.035,1.553)],.009)],'head')
tube('Comms','Extras',violet,[([(.09,-.054,1.532),(.094,-.044,1.55)],.0024)],'head')
tube('Buckle','Original',silver,[([(-.023,-.175,1.01),(.023,-.175,1.01),(.023,-.175,1.043),(-.023,-.175,1.043),(-.023,-.175,1.01)],.0023)],'spine_01')
for s in [-1,1]:
 rows=[]
 for z,x,w,y in [(1.06,0,.048,-.161),(1.134,.006,.058,-.17),(1.206,.025,.077,-.19),(1.265,.039,.078,-.174),(1.306,.052,.054,-.149),(1.32,.063,.071,-.127),(1.366,.055,.069,-.111),(1.396,.044,.05,-.088)]:
  rows.append([(s*(x+w*u),y+.022*u*u,z) for u in [0,.45,1]])
 fabric('Lapel'+str(s),'Original',satin,rows)
 tube('Piping'+str(s),'Original',violet,[([(x,y-.001,z) for x,y,z in [a[0] for a in rows]],.00155)])
 band('Garter'+str(s),'Original',graphite,.112*s,-.06,.683,.085,.097,.038,'thigh_l' if s>0 else 'thigh_r')

# Sculpted upper lid margin and individual lash fans.
from mathutils.bvhtree import BVHTree
surface=BVHTree.FromPolygons([tuple(v.co) for v in base.data.vertices],[tuple(f.vertices) for f in base.data.polygons])
def skin_y(x,z):
 hit=surface.ray_cast(Vector((x,-.32,z)),Vector((0,1,0)))[0]
 return hit.y if hit else -.13
lines=[];brows=[]
for s in (-1,1):
 rows=[];lash=[]
 for i in range(41):
  t=i/40;x=.013+t*.042
  z=1.584+.0054*sin(t*pi*.94)+.001*t-.0043*t**5
  rows.append([(x*s,skin_y(x,z+dz)-.00078,z+dz) for dz in [0,.0033*(1-t**1.5)*min(1,.18+13*t)*(.68+.32*sin(t*4))+.00015]])
  if i%2==0:brows.append(([(x*s,skin_y(x,z)-.00092,z),((x+.0016)*s,skin_y(x+.0016,z+.002)-.0011,z+.002*(1-t))],.00012))
  u=i/40;x=.016+.033*u
  z=1.5643+.00635*sin(pi*u)+.00155*u+.0018*u**8
  y=-.1318-.0051*sin(pi*u)+.006*u**4
  y=min(y,skin_y(x,z+.0015)-.00042)
  lash.append((s*x,y,z))
  if i>9 and i%2==0:lines.append(([(s*x,y,z),(s*(x+.001*u),y-.002,z+.0008),(s*(x+.0036*u),y-.0036,z+.0031*u)],.00012))
 fabric('BrowSculpt'+str(s),'Face',material('Umber'+str(s),'493643',.8),rows,'head')
 lines.append((lash,.00057))
tube('LidLine','Face',material('Kohl','211725'),lines,'head')
tube('BrowDetail','Face',material('BrowHair','382735'),brows,'head')
for s in (-1,1):
 band('BootTrim'+str(s),'Foundation',satin,.165*s,-.029,.135,.046,.057,.127,'calf_l' if s>0 else 'calf_r')
 tube('Delta'+str(s),'Original',violet,[([(.206*s,-.088,1.253),(.225*s,-.089,1.264),(.229*s,-.088,1.242),(.22*s,-.088,1.252)],.00145)],'upperarm_l' if s>0 else 'upperarm_r')


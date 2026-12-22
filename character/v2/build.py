"""Rebuild V2 from pinned CC0 source data. Blender 5.3 Python."""
from anatomy import *
import bpy as b, math, sys, os, random
from mathutils import Vector
from mathutils.kdtree import KDTree
from math import sin,cos,pi,exp
b.ops.wm.read_factory_settings(use_empty=True)
sc=b.context.scene
cache=Path('textures');cache.mkdir(exist_ok=True)
collections={}
def link(o,section):
 if section not in collections:
  c=b.data.collections.new(section);sc.collection.children.link(c);collections[section]=c
 collections[section].objects.link(o)
arm=b.data.armatures.new('AuroraHumanoidRig_V2')
root=b.data.objects.new(arm.name,arm);link(root,'Rig')
b.context.view_layer.objects.active=root;root.select_set(True)
b.ops.object.mode_set(mode='EDIT')
def anchor(data):
 if 'cube_name' in data:return joint(data['cube_name'])
 return verts[data['vertex_indices']].mean(0)
for k,d in rig.items():
 bone=arm.edit_bones.new(k);bone.head=anchor(d['head']);bone.tail=anchor(d['tail']);bone.roll=d['roll']
for k,d in rig.items():
 if d['parent']:arm.edit_bones[k].parent=arm.edit_bones[d['parent']]
for s,k in [(-1,'r'),(1,'l')]:
 for base,start,end,parent in [('hair',(.09,.01,1.52),(.14,.08,1.22),'head'),('hem',(.1,0,.98),(.16,0,.73),'pelvis'),('eye',joint('joint-l-eye'),(.03,-.15,1.566),'head')]:
  bone=arm.edit_bones.new(base+'_'+k);bone.head=Vector((s*start[0],*start[1:]));bone.tail=Vector((s*end[0],*end[1:]));bone.parent=arm.edit_bones[parent]
b.ops.object.mode_set(mode='OBJECT')
kd=KDTree(len(body));weights=[{} for _ in body]
for i in body:kd.insert(verts[i],i)
kd.balance()
for k,entries in skin.items():
 for i,w in entries:
  if i<len(body):weights[i][k]=w
def color(h):return tuple((a/255)**2.2 for a in bytes.fromhex(h))+(1,)
def material(name,h='ffffff',rough=.58,metal=0,tex=None,alpha=False,emit=0):
 m=b.data.materials.new(name);m.use_nodes=True;m.diffuse_color=color(h)
 bs=m.node_tree.nodes.get('Principled BSDF').inputs
 for k,v in [('Base Color',color(h)),('Roughness',rough),('Metallic',metal),('Emission Color',color(h)),('Emission Strength',emit)]:bs[k].default_value=v
 if tex:
  path=cache/Path(tex).name
  path.write_bytes(core.read(tex))
  img=b.data.images.load(str(path.resolve()),check_existing=True)
  node=m.node_tree.nodes.new('ShaderNodeTexImage');node.image=img
  m.node_tree.links.new(node.outputs['Color'],bs['Base Color'])
  if alpha:m.node_tree.links.new(node.outputs['Alpha'],bs['Alpha'])
 return m
def mesh(name,section,coords,st,faces,m,bind=None,sub=0):
 used=sorted({i for face in faces for i,t in face});remap={n:i for i,n in enumerate(used)}
 me=b.data.meshes.new(name);me.from_pydata([coords[i] for i in used],[],[[remap[i] for i,t in face] for face in faces]);me.update()
 o=b.data.objects.new(name,me);link(o,section);me.materials.append(m)
 tex=me.uv_layers.new(name='UVMap')
 for f,poly in zip(faces,me.polygons):
  poly.use_smooth=True
  for loop,(_,t) in zip(poly.loop_indices,f):tex.data[loop].uv=st[t]
 lookup={}
 for local,i in enumerate(used):
  pos=coords[i]
  w=weights[i] if bind=='body' else {bind:1} if isinstance(bind,str) else bind(pos) if bind else weights[kd.find(pos)[1]]
  best=sorted(w.items(),key=lambda it:-it[1])[:4] or [('pelvis',1)]
  for k,wt in best:
   if k not in lookup:lookup[k]=o.vertex_groups.new(name=k)
   lookup[k].add([local],wt/sum(x[1] for x in best),'REPLACE')
 if sub:
  mod=o.modifiers.new('Surface','SUBSURF');mod.levels=mod.render_levels=sub
 o.parent=root;o.modifiers.new('Aurora bind','ARMATURE').object=root
 return o
def tint(o,fn):
 colors=o.data.color_attributes.new(name='Pigment',type='FLOAT_COLOR',domain='POINT')
 for v in o.data.vertices:colors.data[v.index].color=(*fn(*v.co),1)
 o.data.color_attributes.active_color=colors
def accessory(name,asset,m,group='Face',bind='head',warp=None):
 v,st,f=fitted(asset)
 if name=='Brows':v[:,1]-=.009;v[:,2]+=.004
 if name=='Lashes':v[:,1]-=.004
 if name=='Eyes':
  v[:,1]-=.0007
  st=[(cx+(u-cx)*.79,cy+(t-cy)*.79) for u,t in st for cx,cy in [(.29,.30) if u+t<1 else (.707,.705)]]
 if warp:v=np.array([warp(*q) for q in v])
 return mesh(name,group,v,st,f,m,bind)
def pigment(x,y,z):
 def spot(cx,h,w,d):return exp(-((abs(x)-cx)/w)**2-((z-h)/d)**2) if y<-.10 else 0
 blush=spot(.044,1.547,.022,.011);shadow=spot(.032,1.575,.02,.006);rose=spot(0,1.501,.021,.005)
 return (1-.04*shadow,1-.15*blush-.09*shadow-.36*rose,1-.08*blush-.05*shadow-.13*rose)
for i in body:
 x,y,z=verts[i]
 if z>1.45:
  verts[i,2]+=.0028*exp(-((z-1.566)/.018)**2-((abs(x)-.049)/.014)**2) if y<-.10 else 0
  jaw=exp(-((z-1.487)/.035)**2)
  verts[i,0]*=1-.145*jaw*min(1,abs(x)/.048)
  verts[i,0]*=1-.12*exp(-((z-1.528)/.014)**2-(x/.019)**2) if y<-.129 else 1
  verts[i,1]+=.005*exp(-((z-1.531)/.018)**2-(x/.017)**2)*min(1,max(0,(-y-.12)/.02))
  verts[i,2]+=.00205*exp(-((z-1.501)/.012)**2-((abs(x)-.022)/.009)**2) if y<-.115 else 0
bodymat=material('Porcelain',tex='skins/young_caucasian_female2/young_lightskinned_female_diffuse2.png')
base=mesh('BaseBody','Anatomy',verts,uv,groups['body'],bodymat,'body',1)
tint(base,pigment)
eyes=accessory('Eyes','high-poly',material('Glacier',rough=.22,tex='eyes/materials/bluegreen_eye.png'),bind=lambda v:{'eye_l' if v[0]>0 else 'eye_r':1})
for name,asset in [('Lashes','eyelashes03'),('Brows','eyebrow007')]:
 accessory(name,asset,material(name,tex=asset[:-2 if name=='Lashes' else -3]+'s/'+asset+'/'+asset+'.png' if name=='Brows' else 'eyelashes/eyelashes03/eyelashes03.png',alpha=True))
accessory('Teeth','teeth_base',material('Enamel',tex='teeth/teeth_base/teeth.png'))
accessory('Tongue','tongue01',material('Tongue',tex='tongue/tongue01/tongue01_diffuse.png'))
def hairwarp(x,y,z):
 a=min(1,max(0,(1.59-z)*6))
 return (x*(1+.32*a+.09*a*sin(z*31))+a*.014*sin(z*24+9*x),y+.025*a*sin(z*22+16*x)+a*.024,z+.13*max(0,1.55-z))
def hairbind(v):
 a=max(0,min(1,(1.5-v[2])*4))
 return {'head':1-a,'hair_l' if v[0]>0 else 'hair_r':a}
accessory('Hair','long01',material('Ash',tex='hair/long01/long01_diffuse.png',alpha=True),'Hair',hairbind,hairwarp)
graphite=material('Tailoring','22212e',.51)
satin=material('Satin','383448',.34)
violet=material('Edge','9265ff',.41,0,None,False,1.3)
silver=material('Hardware','c9cfdd',.24,.84)
knit=material('Knit','ad9bbb',.8)
def shell(name,section,group,m,keep,offset,sub=1,bind=None):
 faces=[f for f in groups[group] if keep(*np.mean([verts[i] for i,t in f],axis=0))]
 o=mesh(name,section,verts,uv,faces,m,bind,sub)
 for v in o.data.vertices:v.co+=v.normal*offset
 if name=='BaseLayer':
  # Bind the top and shorts edges to a continuous contour.
  for v in o.data.vertices:
   if v.co.z>1.18:
    cut=1.203+.054*min(1,abs(v.co.x)/.078)
    v.co.z=min(v.co.z,cut)
   if v.co.z<.819:v.co.z=max(.774,v.co.z)
 if name=='Stockings':
  for v in o.data.vertices:
   if v.co.z<.24:v.co.z=max(.175,v.co.z)
 if name=='Stockings':
  for v in o.data.vertices:
   if v.co.z>.636:v.co.z=.68+(v.co.z-.68)*.08
 if name in ['Sweater','Jacket']:
  for v in o.data.vertices:
   if abs(v.co.x)>.379:
    a=Vector((np.sign(v.co.x)*.116,-.143,-.128)).normalized()
    origin=Vector((np.sign(v.co.x)*.329,-.026,1.147))
    distance=(v.co-origin).dot(a)
    if distance>.139:v.co-=a*(distance-.164)*.85
 o.data.update()
 return o
def corezone(x,y,z):return abs(x)<.19 and .76<z<1.28
shell('BaseLayer','Foundation','helper-tights',material('Lining','262432'),lambda x,y,z:corezone(x,y,z),.002)
def jacket(x,y,z):
 return z>.993 and z<1.403 and abs(x)<.418 and (y>-.06 or abs(x)>(z-1.175)*.235)
shell('Jacket','Original','helper-tights',graphite,jacket,.009)
shell('Sweater','Casual','helper-tights',knit,lambda x,y,z:1.0<z<1.416 and abs(x)<.432,.012)
shell('Stockings','Original','helper-tights',material('Silk','574150'),lambda x,y,z:.159<z<.691,.003)
accessory('Shoes','shoes03',material('Leather','201e2b',.35),'Foundation',None,lambda x,y,z:(x+(x-np.sign(x)*.17)*.085,(y+.08)*1.06-.08,z))
def fabric(name,group,m,rows,bind=None,wrap=False):
 n=len(rows[0]);f=[];st=[]
 for j,row in enumerate(rows):
  for i,q in enumerate(row):
   st.append((i/(n-1),j/(len(rows)-1)))
   if j and (i or wrap):
    a=j*n+i;c=j*n+(i-1)%n;f.append([(k,k) for k in (c-n,a-n,a,c)])
 return mesh(name,group,sum(rows,[]),st,f,m,bind)
def skirtbind(v):
 w=min(1,max(0,(.97-v[2])*4))
 return {'pelvis':1-w,'hem_l' if v[0]>0 else 'hem_r':w}
def panel(name,group,m,sections,freq=24):
 rows=[]
 for z,w,d,y,r in sections:
  row=[]
  for i in range(192):
   a=2*pi*i/192;k=1+r*(sin(freq*a)+.3*sin(2*freq*a))
   row.append((w*sin(a)*k,y-d*cos(a)*k,z))
  rows.append(row)
 return fabric(name,group,m,rows,skirtbind,True)
panel('Pleats','Original',graphite,[(.731,.243,.184,-.038,.052),(.79,.235,.169,-.03,.046),(.9,.205,.135,-.018,.032),(.968,.173,.125,-.04,.02),(1.044,.15,.113,-.055,0)])
panel('Border','Original',violet,[(.74,.243,.184,-.038,.052),(.743,.243,.184,-.038,.052)])
panel('DaySkirt','Casual',satin,[(.596,.302,.198,-.044,.035),(.85,.224,.16,-.02,.024),(.963,.18,.13,-.04,.014),(1.036,.15,.117,-.05,0)],12)
panel('Belt','Original',satin,[(1.003,.166,.122,-.05,0),(1.049,.154,.117,-.054,0)])

exec(Path('detail.py').read_text())
for o in list(sc.objects):
 if o.type!='MESH':continue
 b.context.view_layer.objects.active=o
 if 'Surface' in o.modifiers:b.ops.object.modifier_apply(modifier='Surface')
# Subdivision shifts extrema. Apply one uniform correction to geometry and rest joints.
from mathutils import Matrix
height=max(v.co.z for v in base.data.vertices)-min(v.co.z for v in base.data.vertices)
correction=Matrix.Scale(1.68/height,4)
arm.transform(correction)
for part in sc.objects:
 if part.type=='MESH':part.data.transform(correction)
# Limited sculpt tests on the continuous face. No action retargeting.
for o in [base,*[v for v in sc.objects if v.name.startswith(('Brow','LidLine','Lashes'))]]:
 o.shape_key_add(name='Basis')
 for label in ('SmileStudy','FocusStudy'):
  shape=o.shape_key_add(name=label,from_mix=False);shape.value=0
  for v in shape.data:
   x,y,z=v.co
   if y>-.095 or z<1.46:continue
   side=1 if x>0 else -1
   def gauss(cx,h,w,d):return exp(-((abs(x)-cx)/w)**2-((z-h)/d)**2)
   if label=='SmileStudy':
    lift=gauss(.022,1.502,.014,.013)
    v.co.z+=.0023*lift+.002*gauss(.042,1.544,.02,.018)
    v.co.x+=side*.002*lift
    v.co.y-=.0015*gauss(.042,1.544,.02,.018)
   else:
    v.co.z+=(.0031 if x>0 else -.0011)*gauss(.028,1.585,.024,.009)
def export(filename,selected):
 b.ops.object.select_all(action='DESELECT')
 for section in ['Rig',*selected]:
  for o in collections[section].objects:o.select_set(True)
 b.ops.export_scene.gltf(filepath=str(Path(filename+'.glb').resolve()),use_selection=True,export_format='GLB',export_animations=False,export_vertex_color='ACTIVE',export_apply=False,export_skins=True,export_all_influences=False,export_image_format='AUTO')
 # Flatten identity armature parent only. Bind matrices remain in world space.
 import struct
 path=Path(filename+'.glb')
 rawdata=path.read_bytes()
 end=20+int.from_bytes(rawdata[12:16],'little')
 doc=json.loads(rawdata[20:end])
 roots=doc['scenes'][0]['nodes']
 for i in list(roots):
  node=doc['nodes'][i]
  if any(k in node for k in ['matrix','translation','rotation','scale']):continue
  for j in list(node.get('children',[])):
   if 'skin' in doc['nodes'][j]:
    node['children'].remove(j);roots.append(j)
 for geo in doc['meshes']:
  if 'weights' in geo:geo['weights']=[0.]*len(geo['weights'])
 data=json.dumps(doc,separators=(',',':')).encode();data+=b' '*(-len(data)%4)
 path.write_bytes(rawdata[:8]+struct.pack('<II',20+len(data)+len(rawdata)-end,len(data))+b'JSON'+data+rawdata[end:])
if '--full' in sys.argv:
 for o in collections['Casual'].objects:o.hide_set(True);o.hide_render=True
 # Blender preview uses the same silver/lavender ramp as the real-time material.
 nodes=b.data.materials['Ash'].node_tree
 shader=nodes.nodes.get('Principled BSDF')
 tex=shader.inputs['Base Color'].links[0].from_node
 ramp=nodes.nodes.new('ShaderNodeValToRGB')
 ramp.color_ramp.elements[0].color=(.13,.098,.2,1)
 ramp.color_ramp.elements[1].position=.28
 ramp.color_ramp.elements[1].color=(.77,.68,.94,1)
 nodes.links.new(tex.outputs['Color'],ramp.inputs[0]);nodes.links.new(ramp.outputs[0],shader.inputs['Base Color'])
 for obj in [base,b.data.objects['Waves']]:
  tree=obj.data.materials[0].node_tree
  pigment_node=tree.nodes.new('ShaderNodeVertexColor');pigment_node.layer_name=obj.data.color_attributes.active_color.name
  socket=tree.nodes.get('Principled BSDF').inputs['Base Color']
  mix=tree.nodes.new('ShaderNodeMixRGB');mix.blend_type='MULTIPLY';mix.inputs[0].default_value=1
  if socket.links:tree.links.new(socket.links[0].from_socket,mix.inputs[1])
  else:mix.inputs[1].default_value=socket.default_value
  tree.links.new(pigment_node.outputs['Color'],mix.inputs[2]);tree.links.new(mix.outputs[0],socket)
 b.ops.file.pack_all()
 b.ops.wm.save_as_mainfile(filepath=str(Path('Aurora_Character_Master.blend').resolve()))
 nodes.links.new(tex.outputs['Color'],shader.inputs['Base Color'])
 for obj in [base,b.data.objects['Waves']]:
  tree=obj.data.materials[0].node_tree
  socket=tree.nodes.get('Principled BSDF').inputs['Base Color']
  mix=socket.links[0].from_node
  if mix.inputs[1].links:tree.links.new(mix.inputs[1].links[0].from_socket,socket)
  else:tree.links.remove(socket.links[0])
 for o in collections['Casual'].objects:o.hide_set(False);o.hide_render=False
 for name,sections in [('Aurora_Base',['Anatomy','Face','Foundation']),('Aurora_Hair_Original',['Hair']),('Outfit_Original',['Original','Extras']),('Outfit_Casual',['Casual'])]:export(name,sections)
export('Study',['Anatomy','Face','Foundation','Hair','Original','Casual','Extras'])



import * as T from 'three'
import {GLTFLoader} from 'three/addons/loaders/GLTFLoader.js'
import {OrbitControls} from 'three/addons/controls/OrbitControls.js'


const $=id=>document.getElementById(id), canvas=document.querySelector('canvas'), stage=canvas.parentElement
const renderer=new T.WebGLRenderer({canvas,alpha:true,antialias:true,preserveDrawingBuffer:true})
const scene=new T.Scene(),camera=new T.PerspectiveCamera(26,1,.01,30),orbit=new OrbitControls(camera,canvas)
function view(y=.84,z=4.05,x=0){
 camera.position.set(x,y,z);orbit.target.set(0,y,0);orbit.update()
}
view()
$('face').onclick=()=>view(1.564,.74)
$('full').onclick=()=>view()
$('back').onclick=()=>view(.84,-4.05)
$('compare').disabled=$('ref').src.endsWith(',')
$('compare').onclick=()=>$('ref').hidden=!$('ref').hidden
let bg=0
$('bg').onclick=()=>stage.style.background=['','#eef0f4','transparent'][++bg%3]
$('snap').onclick=()=>{let a=document.createElement('a');a.href=canvas.toDataURL();a.download='Aurora.png';a.click()}
new ResizeObserver(()=>{let w=stage.clientWidth,h=stage.clientHeight;camera.aspect=w/h;camera.updateProjectionMatrix();renderer.setSize(w,h,false)}).observe(stage)
scene.add(new T.HemisphereLight(0xfff5ff,0xd3c6ef,1.22))
function light(color,p,x,y,z){let l=new T.DirectionalLight(color,p);l.position.set(x,y,z);scene.add(l);return l}
let key=light(0xffe6dd,2.1,3,4,5)
light(0xb293ff,3,-4,2,-3);light(0xbedaff,1.5,2,1,-2)
$('light').oninput=()=>key.intensity=+$('light').value
const start=performance.now()
const read=s=>Uint8Array.from(atob(s),c=>c.charCodeAt(0)).buffer
const packages=EMBEDDED_PACKS
async function asset(key){
 const {data,hash}=packages[key],buf=read(data)
 if(buf.byteLength>33554432||new DataView(buf).getUint32(0,true)!==0x46546c67)throw Error(key)
 const digest=await crypto.subtle.digest('SHA-256',buf)
 if(Array.from(new Uint8Array(digest)).map(x=>x.toString(16).padStart(2,'0')).join('')!==hash)throw Error(key)
 const header=JSON.parse(new TextDecoder().decode(new Uint8Array(buf,20,new DataView(buf).getUint32(12,true))))
 if([...header.buffers,...(header.images||[])].some(x=>x.uri)||header.nodes.length>512)throw Error(key)
 return new GLTFLoader().parseAsync(buf,'')
}
Promise.all([asset('Base'),asset('V1')]).then(async ([g,legacy])=>{
 const old=legacy.scene;scene.add(old);old.visible=false
 old.traverse(o=>{if(o.isMesh){o.material.side=T.DoubleSide;o.morphTargetInfluences?.fill(0)}})
 const main=g.scene.getObjectByName('BaseBody').skeleton
 const failed=[]
 for(const key of ['Hair','Original','Casual']){
 try{
 const pack=await asset(key),items=[]
 pack.scene.traverse(o=>{if(o.isSkinnedMesh)items.push(o)})
 if(!items.length||items.some(o=>o.skeleton.bones.length!==main.bones.length||o.skeleton.bones.some((b,i)=>b.name!==main.bones[i].name||b.parent.name!==main.bones[i].parent.name||o.skeleton.boneInverses[i].elements.some((x,j)=>Math.abs(x-main.boneInverses[i].elements[j])>1e-5))))throw Error('bind '+key)
 for(const o of items){o.bind(main,o.bindMatrix.clone());g.scene.add(o)}
 }catch(e){failed.push(key);console.warn(e.message)}
 }
 const model=g.scene,parts={},bones={}
 scene.add(model)
 model.traverse(o=>{
 if(o.isBone)bones[o.name]=o
 if(!o.isMesh)return
 parts[o.name]=o
 const m=o.material;m.side=T.DoubleSide;o.frustumCulled=false
 if(['Brows','Lashes','Hair'].includes(o.name)){m.transparent=false;m.alphaTest=.025}
 if(o.name==='Waves'){
 m.onBeforeCompile=shader=>{shader.fragmentShader=shader.fragmentShader.replace('#include <color_fragment>',`#include <color_fragment>
 float u=vUv.x+.012*sin(18.*vUv.y+vUv.x*6.);
 float f=.99+.055*sin(u*125.)+.035*sin(u*230.+vUv.y*5.)+.03*sin(u*413.);
 diffuseColor.rgb*=f;
 `)}
 m.defines={...m.defines,USE_UV:''}
 }
 if(o.name==='Eyes'){m.color.setRGB(.56,.71,.83);m.roughness=.16
 m.onBeforeCompile=shader=>{shader.fragmentShader=shader.fragmentShader.replace('#include <map_fragment>',`#include <map_fragment>
 vec2 pos=vMapUv-(vMapUv.x>.50?vec2(.707,.297):vec2(.29,.702));
 diffuseColor.rgb*=.72+.28*smoothstep(-.05,.08,pos.y);
 diffuseColor.rgb+=vec3(2.)*(1.-smoothstep(.012,.017,length(pos+vec2(.03,.041))));
 diffuseColor.rgb+=vec3(.76)*(1.-smoothstep(.005,.009,length(pos-vec2(.043,.032))));
 `)}}
 if(o.name==='BaseBody'){m.color.setRGB(1.04,.94,1.06);m.roughness=.68}
 if(o.name==='Roots')m.color.setRGB(.29,.245,.37)
 if(o.name==='Hair'){m.color.setRGB(1,1,1);m.roughness=.57
 m.onBeforeCompile=shader=>{shader.fragmentShader=shader.fragmentShader.replace('#include <map_fragment>', '#include <map_fragment>\n diffuseColor.rgb=vec3(.69,.61,.89)*(.25+2.7*sqrt(diffuseColor.g));')}}
 })
 function rotate(bone,axis,theta){
  model.updateMatrixWorld(true)
  const q=bone.parent.getWorldQuaternion(new T.Quaternion()).invert()
  bone.quaternion.premultiply(new T.Quaternion().setFromAxisAngle(axis.applyQuaternion(q),theta))
 }
 for(const [suffix,sign] of [['l',1],['r',-1]]){
  rotate(bones['upperarm_'+suffix],new T.Vector3(0,0,1),-.48*sign)
  rotate(bones['lowerarm_'+suffix],new T.Vector3(1,0,0),.55)
  rotate(bones['thigh_'+suffix],new T.Vector3(0,0,1),-.089*sign)
 }
const original=['Jacket','Lapel1','Lapel-1','Piping1','Piping-1','Delta1','Delta-1']
const hose=['Stockings','Garter1','Garter-1']
const accessories=['Choker','A','Headset','Comms']
const skirts=['Pleats','Border','DaySkirt','Belt','Buckle']
const attire=[...original,...hose,...skirts,...accessories,'Sweater']
const settings=['top','bottom','hos','neck','ear','tint']
const show=(keys,val)=>keys.forEach(k=>{if(parts[k])parts[k].visible=val})
const keyName='aurora.v2.outfit.1'
function apply(){
 const jacket=$('top').value==='Jacket',pleats=$('bottom').value==='Pleats'
 if(failed.includes('Original')||failed.includes('Casual')){
 show(attire,false)
 if(!failed.includes('Original'))show([...original,'Pleats','Belt','Buckle','Border',...hose],true)
 else if(!failed.includes('Casual'))show(['Sweater','DaySkirt'],true)
 return
 }
 show(original,jacket);show(['Sweater'],!jacket)
 show(['Pleats','Border'],pleats);show(['DaySkirt'],!pleats)
 show(['Belt','Buckle'],jacket);show(hose,$('hos').checked)
 show(['Choker','A'],$ ('neck').checked);show(['Headset','Comms'],$ ('ear').checked)
 for(let k of attire){
  const m=parts[k]?.userData.regular
  if(m?.name==='Edge'){m.color.set($('tint').value);m.emissive.set($('tint').value)}
 }
 if($('mode').value==='base')show(attire,false)
}
function outfit(which){
 const first=which!=='Casual'
 $('set').value=first?'Original':'Casual'
 $('top').selectedIndex=$('bottom').selectedIndex=first?0:1
 $('hos').checked=$('neck').checked=first;$('ear').checked=true
 apply()
}
function accept(data){
 if(!data||Object.keys(data).sort().join(',')!==[...settings,'set'].sort().join(','))throw Error('schema')
 for(let k of [...settings,'set']){
 const e=$(k)
 if(e.type==='checkbox'?typeof data[k]!=='boolean':!Array.from(e.options).some(o=>o.value===data[k]))throw Error(k)
 }
 for(let k of [...settings,'set']){const e=$(k);e[e.type==='checkbox'?'checked':'value']=data[k]}
 apply()
}
$('import').onchange=async()=>{
 try{const file=$('import').files[0];if(!file||file.size>2048)throw Error();accept(JSON.parse(await file.text()));$('status').textContent='Комплект загружен'}
 catch{outfit('Original');$('status').textContent='Некорректный комплект • Original'}
}
function save(){
 const object=Object.fromEntries(settings.map(k=>[k,$(k).type==='checkbox'?$(k).checked:$(k).value]))
 try{localStorage.setItem(keyName,JSON.stringify({...object,set:$('set').value}));$('status').textContent='Наряд сохранён'}catch{$('status').textContent='Хранилище браузера недоступно'}
}
function restore(){
 outfit('Original')
 try{
 const obj=JSON.parse(localStorage.getItem(keyName))
 if(!obj)return
 for(let k of [...settings,'set']){
 const e=$(k)
 if(e.type==='checkbox'){if(typeof obj[k]!=='boolean')throw Error();e.checked=obj[k]}
 else{if(!Array.from(e.options).some(o=>o.value===obj[k]))throw Error();e.value=obj[k]}
 }
 apply()
 }catch{outfit('Original');$('tint').selectedIndex=0;apply()}
}
$('set').onchange=()=>outfit($('set').value)
for(const k of settings)$(k).onchange=apply
$('save').onclick=save;$('reset').onclick=()=>{$('tint').selectedIndex=0;outfit('Original');save()}
const helper=new T.SkeletonHelper(model)
helper.material.depthTest=false;helper.renderOrder=10;helper.visible=false;scene.add(helper)
const wire=new T.MeshBasicMaterial({wireframe:true,color:0xb69bff})
const uv=new T.MeshBasicMaterial({side:T.DoubleSide})
uv.defines={USE_UV:''}
uv.onBeforeCompile=shader=>{shader.fragmentShader=shader.fragmentShader.replace('#include <color_fragment>', 'diffuseColor.rgb=vec3(.17,.08,.28)+.46*mod(floor(16.*vUv.x)+floor(16.*vUv.y),2.);')}
const heat=new T.MeshBasicMaterial({vertexColors:true})
const geo=parts.BaseBody.geometry,idx=parts.BaseBody.skeleton.bones.indexOf(bones.upperarm_l)
const values=[]
for(let i=0;i<geo.attributes.position.count;i++){
 let w=0
 for(let j=0;j<4;j++)if(geo.attributes.skinIndex.getComponent(i,j)===idx)w+=geo.attributes.skinWeight.getComponent(i,j)
 values.push(w,.12+.4*w,1-w)
}
const heatGeometry=geo.clone();heatGeometry.setAttribute('color',new T.Float32BufferAttribute(values,3))
for(const o of Object.values(parts))o.userData.regular=o.material
function mode(name){
 $('mode').value=name;model.visible=name!=='v1';old.visible=!model.visible
 helper.visible=name==='bone'
 parts.BaseBody.geometry=name==='weight'?heatGeometry:geo
 for(const o of Object.values(parts))o.material=name==='wire'?wire:name==='uv'?uv:name==='weight'&&o===parts.BaseBody?heat:o.userData.regular
 apply()
 if(name==='weight')show(attire,false)
}
$('mode').onchange=()=>mode($('mode').value)
$('lighting').onchange=()=>{
 const pos=[[3,4,5],[-5,1,1],[0,2,6]][$('lighting').selectedIndex]
 key.position.set(...pos)
}
const mapView=document.createElement('canvas');mapView.width=mapView.height=360
mapView.style.cssText='position:absolute;bottom:22px;right:20px;width:min(42%,360px);height:auto;background:#18182b'
mapView.hidden=true;stage.append(mapView)
$('maps').onchange=()=>{
 const map=parts[$('maps').value]?.userData.regular.map
 mapView.hidden=!map
 if(map){let c=mapView.getContext('2d');c.clearRect(0,0,360,360);c.drawImage(map.image,0,0,360,360)}
}
const eyeNames=['eye_l','eye_r'],rest=eyeNames.map(k=>bones[k].quaternion.clone())
function facial(){
 for(const o of Object.values(parts)){
  if(!o.morphTargetDictionary)continue
  for(let [key,id] of Object.entries(o.morphTargetDictionary))o.morphTargetInfluences[id]=+(key==='SmileStudy'?$('smile'):$('thought')).value
 }
 eyeNames.forEach((k,i)=>{bones[k].quaternion.copy(rest[i]);rotate(bones[k],new T.Vector3(0,1,0),+$('eyes').value)})
}
restore()
$('status').textContent=failed.length?'Недоступно: '+failed.join(', '):'V2   /   Проверка формы'
function render(){facial();renderer.render(scene,camera)}
let id,deadline=0,count=0,from=performance.now(),nowAngle=0,turn=false,previous=0
$('orbit').onclick=()=>{turn=true;nowAngle=0}
$('pause').onclick=()=>turn=false
function tick(now){
 const fps=+$('limit').value
 if(!fps||document.hidden)return
 if(now>=deadline){
 if(turn){nowAngle+=Math.min(.1,(now-previous)/1000)*.48;view(.84,4.05*Math.cos(nowAngle),4.05*Math.sin(nowAngle))}
 previous=now;render();count++
 if(now-from>=1000){$('stats').textContent=(count*1000/(now-from)).toFixed(1)+' fps   ·   '+renderer.info.render.triangles+' △   ·   '+renderer.info.render.calls+' draw calls';count=0;from=now}
 deadline=(now-deadline>1000/fps?now:deadline)+1000/fps
 }
 id=requestAnimationFrame(tick)
}
function resume(){cancelAnimationFrame(id);deadline=previous=from=performance.now();count=0;canvas.hidden=!+$('limit').value;id=requestAnimationFrame(tick)}
document.onvisibilitychange=resume;$('limit').onchange=resume
resume()
window.qa={render,renderer,view,model,bones,parts,outfit,save,restore,mode,apply,failed,ms:performance.now()-start,freeze:()=>cancelAnimationFrame(id)}
}).catch(e=>{console.error(e.message);$('status').textContent='Ошибка модели • '+e.message})

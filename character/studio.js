import * as T from 'three'
import {GLTFLoader} from 'three/addons/loaders/GLTFLoader.js'
import {OrbitControls} from 'three/addons/controls/OrbitControls.js'
import {poses,emotions,events} from './catalog.json'
import clips from './clips.json'
const $=id=>document.getElementById(id), canvas=document.querySelector('canvas'), stage=canvas.parentElement
const renderer=new T.WebGLRenderer({canvas,alpha:true,antialias:true,preserveDrawingBuffer:true})
const scene=new T.Scene(),camera=new T.PerspectiveCamera(26,1,.01,30),orbit=new OrbitControls(camera,canvas)
function view(y=.84,z=4.05,x=0){
 camera.position.set(x,y,z);orbit.target.set(0,y,0);orbit.update()
}
view()
$('face').onclick=()=>view(1.532,.89)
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
let ctx,source,analyser,data,jaw=0,request=0
function stop(){
 request++;if(source){source.onended=null;source.stop();source.disconnect();source=null}jaw=0
}
$('stop').onclick=stop
$('sound').onclick=async()=>{
 stop();const token=request,f=$('wav').files[0]
 if(!f||f.size>16777216)return alert('Выбери WAV до 16 МБ')
 try{
 ctx??=new AudioContext();await ctx.resume()
 const bytes=await f.arrayBuffer()
 if(new DataView(bytes).getUint32(8)!==0x57415645)throw Error()
 const buffer=await ctx.decodeAudioData(bytes)
 if(token!==request)return
 analyser=ctx.createAnalyser();analyser.fftSize=1024;data=new Float32Array(1024)
 source=ctx.createBufferSource();source.buffer=buffer;source.connect(analyser).connect(ctx.destination);source.onended=()=>{source=null;jaw=0};source.start()
 }catch{alert('WAV не читается')}
}
function options(id,o){for(let name of Object.keys(o))$(id).add(new Option(name,name))}
options('clip',clips);options('pose',poses);options('mood',emotions);options('mix',emotions);options('event',events)
const start=performance.now()
const bytes=Uint8Array.from(atob('MODEL_BYTES'),c=>c.charCodeAt(0))
new GLTFLoader().parse(bytes.buffer,'',g=>{
 const model=g.scene,mixer=new T.AnimationMixer(model),morphs=[],bones={}
 scene.add(model)
 model.traverse(o=>{
 if(o.isMesh){o.material.side=T.DoubleSide;o.frustumCulled=false;if(o.morphTargetDictionary)morphs.push(o)}
 if(o.isBone)bones[o.name]=o
 })
 const actions=Object.fromEntries(g.animations.map(c=>[c.name,mixer.clipAction(c)]))
 let active,playing=true,demo=false,elapsed=0,previous=0,count=0,from=0,nextBlink=2,seed=53,extra={},demoIndex=0
 function play(name,fade=.32){
 if(!fade)mixer.stopAllAction();else if(active&&active!==actions[name])active.fadeOut(fade)
 active=actions[name].reset();active.clampWhenFinished=true
 active.setLoop(clips[name].loop?T.LoopRepeat:T.LoopOnce,clips[name].loop?Infinity:1)
 active.play();if(fade)active.fadeIn(fade)
 $('clip').value=name;$('status').textContent=name
 }
 function pause(p){playing=!p;$('play').textContent=p?'Пуск':'Пауза'}
 function manual(){demo=false;$('demo').textContent='Auto Demo'}
 $('clip').onchange=()=>{manual();play($('clip').value);pause(false)}
 $('event').onchange=()=>{manual();stop();let [name,m]=events[$('event').value];$('mood').value=m;$('amount').value=0;$('pose').selectedIndex=0;play(name);pause(false)}
 $('play').onclick=()=>{if(active.paused&&active.time>=active.getClip().duration)play($('clip').value,0);pause(playing)}
 $('time').oninput=()=>{manual();pause(true);mixer.stopAllAction();play($('clip').value,0);active.time=active.getClip().duration*+$('time').value}
 $('step').onclick=()=>{pause(true);active.paused=false;active.time=Math.min(active.getClip().duration,active.time+1/60)}
 function sequence(){
 let item=Object.values(events)[demoIndex%Object.keys(events).length]
 play(item[0]);$('mood').value=item[1];$('event').selectedIndex=demoIndex%Object.keys(events).length
 if(!demoIndex)play('greet_wave')
 if(demoIndex%3===1)view(1.53,.92);else view(1.06,3.04)
 demoIndex++
 }
 $('demo').onclick=()=>{if(demo)return manual();demo=true;demoIndex=0;elapsed=0;sequence();pause(false);$('demo').textContent='Стоп'}
 play('idle_breathing',0)
 function frame(dt){
 for(let [k,q] of Object.entries(extra))bones[k].quaternion.copy(q)
 extra={}
 if(playing&&active.paused&&!demo)play('idle_breathing')
 if(playing){elapsed+=dt;if(demo&&elapsed>=4){sequence();elapsed=0}}
 mixer.update(playing?dt*+$('speed').value:0)
 const t=mixer.time, micro=$('micro').checked
 for(let [k,r] of Object.entries(poses[$('pose').value])){
 let bone=bones[k];extra[k]=bone.quaternion.clone();bone.quaternion.multiply(new T.Quaternion().setFromEuler(new T.Euler(...r.map(T.MathUtils.degToRad))))
 }
 let weights={}
 for(let [id,str] of [['mood','power'],['mix','amount']])for(let [k,v] of Object.entries(emotions[$(id).value]))weights[k]=(weights[k]||0)+v*+$(str).value
 if(micro){
 if(t>nextBlink+.15){seed=seed*16807%2147483647;nextBlink=t+2.6+seed/2147483647*3}
 for(let k of ['blinkL','blinkR'])weights[k]=Math.max(weights[k]||0,1-Math.abs(t-nextBlink)*8)
 }
 weights.look=(weights.look||0)+ +$('look').value+(micro?.09*(1+Math.sin(2*t)):0)
 if(weights.wide){weights.wide*=1-Math.max(weights.blinkL||0,weights.blinkR||0)}
 if(source){analyser.getFloatTimeDomainData(data);let rms=Math.sqrt(data.reduce((a,x)=>a+x*x,0)/data.length);jaw+=(Math.min(1,Math.max(0,rms-.008)*7)-jaw)*(1-Math.exp(-dt*30));weights.jaw=jaw}
 for(let o of morphs)for(let [k,i] of Object.entries(o.morphTargetDictionary))o.morphTargetInfluences[i]=T.MathUtils.clamp(weights[k]||0,k==='look'?-1:0,1)
 $('time').value=active.time/active.getClip().duration
 renderer.render(scene,camera)
 }
 const loadMs=performance.now()-start
 let timer,deadline=0
 function tick(now){
 const fps=parseInt($('fps').value)
 if(!fps||document.hidden){previous=0;return}
 const period=1000/fps
 if(now>=deadline){
 // Retain sub-frame timing error without replaying missed frames on resume.
 deadline=(deadline===0||now-deadline>=period ? now : deadline)+period
 frame(previous?Math.min(.25,(now-previous)/1000):0);previous=now;count++
 if(now-from>=1000){$('stats').textContent=(1000*count/(now-from)).toFixed(1)+' fps   ·   '+renderer.info.render.triangles+' △';count=0;from=now}
 }
 timer=requestAnimationFrame(tick)
 }
 function resume(){cancelAnimationFrame(timer);previous=deadline=count=0;from=performance.now();canvas.hidden=!parseInt($('fps').value);timer=requestAnimationFrame(tick)}
 $('fps').onchange=resume;document.onvisibilitychange=resume
 window.preview={frame,view,play,loadMs,actions,morphs,renderer,model,freeze(){cancelAnimationFrame(timer)},get jaw(){return jaw}}
 resume()
},e=>$('status').textContent=e.message)

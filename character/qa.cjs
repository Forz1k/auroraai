const {chromium}=require('playwright'),fs=require('fs'),assert=require('node:assert')
;(async()=>{
let b=await chromium.launch({channel:'msedge',args:['--enable-unsafe-swiftshader']})
try{
let p=await b.newPage({viewport:{width:930,height:740}}),errors=[]
p.on('pageerror',e=>errors.push(e.message))
await p.goto(require('url').pathToFileURL(process.cwd()+'/Studio.html').href)
await p.waitForFunction(()=>window.preview)
const report=await p.evaluate(({poses,emotions,events,clips})=>{
const {actions,renderer,frame,play,morphs,model,loadMs}=preview
preview.freeze()
const gl=renderer.getContext(),ext=gl.getExtension('WEBGL_debug_renderer_info')
const shapes=[...new Set(morphs.flatMap(o=>Object.keys(o.morphTargetDictionary)))]
const check=(v,m)=>{if(!v)throw Error(m)}
const moving=[]
for(const [id,d] of Object.entries(clips)){
 const c=actions[id].getClip()
 check(Math.abs(c.duration-d.seconds)<.001,id)
 check(c.tracks.some(t=>t.values.some((val,i)=>Math.abs(val-t.values[i%t.getValueSize()])>.0001)),id)
 if(d.loop)for(let t of c.tracks)check(t.values.slice(0,t.getValueSize()).every((v,i)=>Math.abs(v-t.values[t.values.length-t.getValueSize()+i])<.001),'loop')
 play(id,0);frame(c.duration*.5);moving.push(id)
}
for(const [k,v] of Object.entries(emotions)){
 check(Object.keys(v).every(s=>shapes.includes(s)),k)
 document.querySelector('#mood').value=k;frame(.01)
}
for(const [k,v] of Object.entries(poses)){
 check(Object.keys(v).every(s=>model.getObjectByName(s)?.isBone),k)
 document.querySelector('#pose').value=k;frame(.01)
}
for(const [id,[c,m]] of Object.entries(events))check(actions[c]&&emotions[m],id)
const start=performance.now()
for(let i=0;i<30;i++){frame(1/30);gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,new Uint8Array(4))}
const ms=(performance.now()-start)/30
return {renderer:ext?gl.getParameter(ext.UNMASKED_RENDERER_WEBGL):'unknown',loadMs,ms,fps:1000/ms,triangles:renderer.info.render.triangles,calls:renderer.info.render.calls,moving,shapes,poses:Object.keys(poses).length,emotions:Object.keys(emotions).length,glError:gl.getError()}
},{...require('./catalog.json'),clips:require('./clips.json')})
report.edge=b.version()
if(process.argv[2]){
 await p.setInputFiles('#wav',process.argv[2])
 await p.click('#sound')
 await p.waitForFunction(()=>{preview.frame(.035);return preview.jaw>.02},null,{timeout:8000})
 report.pcmActive=true
 await p.click('#stop');report.cancelled=await p.evaluate(()=>preview.jaw===0)
 assert(report.cancelled)
}
await p.selectOption('#fps','0 Hidden')
report.hidden=await p.locator('canvas').isHidden()
assert(report.hidden);assert(!report.glError);assert.deepEqual(errors,[])
console.log(report);fs.writeFileSync('qa.json',JSON.stringify(report,null,2))
}finally{await b.close()}
})()

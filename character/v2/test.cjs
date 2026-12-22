const {chromium}=require('playwright'),fs=require('fs'),assert=require('node:assert')
;(async()=>{
let b=await chromium.launch({channel:'msedge'})
try{
 const p=await b.newPage({viewport:{width:1600,height:1000}})
 const errors=[]
 p.on('pageerror',e=>errors.push(e.message));p.on('console',m=>{if(m.type()==='error')errors.push(m.text().slice(0,200))})
 const url=require('url').pathToFileURL(process.cwd()+'/Studio-V2.html').href
 await p.goto(url);await p.waitForFunction(()=>window.qa)
 const report=await p.evaluate(async()=>{
 const {parts,bones,renderer,ms,failed,mode,outfit,save,restore,render}=qa
 const gl=renderer.getContext(),ext=gl.getExtension('WEBGL_debug_renderer_info')
 const result={renderer:gl.getParameter(ext.UNMASKED_RENDERER_WEBGL),ms,failed,bones:Object.keys(bones).length,meshes:Object.keys(parts).length,canvas:[gl.drawingBufferWidth,gl.drawingBufferHeight]}
 const wait=ms=>new Promise(r=>setTimeout(r,ms))
 const identity=parts.BaseBody.uuid
 const metric=()=>({calls:renderer.info.render.calls,triangles:renderer.info.render.triangles,textures:renderer.info.memory.textures})
 const check=(v,m)=>{if(!v)throw Error(m)}
 check(!failed.length,'pack load')
 for(let n of ['Original','Casual']){
 outfit(n);render();result[n]=metric()
 check(parts.Jacket.visible===(n==='Original')&&parts.Sweater.visible===(n==='Casual'),'top')
 check(parts.BaseLayer.visible&&parts.BaseBody.visible,'foundation')
 }
 let times=[]
 for(let i=0;i<30;i++){
 const start=performance.now();outfit(i%2?'Original':'Casual');render()
 gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,new Uint8Array(4));times.push(performance.now()-start)
 check(parts.BaseBody.uuid===identity&&parts.Jacket.skeleton===parts.BaseBody.skeleton&&parts.Sweater.skeleton===parts.Jacket.skeleton,'rebind')
 }
 result.switchAndReadbackMs=times
 for(let name of ['bone','weight','uv','wire','v1','base','beauty']){
 mode(name);render();check(gl.getError()===0,name)
 }
 for(const k of ['smile','thought']){
 const input=document.getElementById(k);input.value='.6';render()
 check(parts.BaseBody.morphTargetInfluences[k==='smile'?0:1]===.6,k);input.value='0'
 }
 localStorage.setItem('aurora.v2.outfit.1','?');restore();check(parts.Jacket.visible,'fallback')
 outfit('Casual');save()
 result.persistentID=parts.BaseBody.uuid===identity
 result.samples={}
 let frames=[],orig=renderer.render.bind(renderer)
 renderer.render=(...args)=>{orig(...args);frames.push(performance.now())}
 for(let cap of ['60','30','12','0']){
 const el=document.getElementById('limit');el.value=cap;el.dispatchEvent(new Event('change'))
 await wait(600);frames=[];let start=performance.now();await wait(4000)
 const span=performance.now()-start,dt=frames.slice(1).map((t,i)=>t-frames[i]).sort((a,b)=>a-b)
 result.samples[cap]={frames:frames.length,ms:span,fps:frames.length*1000/span,p95:dt[Math.floor(.95*dt.length)]??null}
 }
 check(result.samples[0].frames===0,'hidden')
 return result
 })
 await p.reload();await p.waitForFunction(()=>window.qa)
 report.persisted=await p.evaluate(()=>qa.parts.Sweater.visible&&!qa.parts.Jacket.visible)
 assert(report.persisted)
 await p.setInputFiles('#import',{name:'test.json',mimeType:'application/json',buffer:Buffer.from('{"url":"file:///x"}')})
 await p.waitForFunction(()=>qa.parts.Jacket.visible)
 report.invalidRejected=true
 report.browser=b.version();report.errors=errors
 fs.writeFileSync('performance.json',JSON.stringify(report,null,2))
 assert.deepEqual(errors,[])
}finally{await b.close()}
})()

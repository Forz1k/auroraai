const {chromium}=require('playwright'),fs=require('fs')
;(async()=>{
let b=await chromium.launch({channel:'msedge'})
try{
const p=await b.newPage({viewport:{width:2560,height:1440}})
await p.goto(require('url').pathToFileURL(process.cwd()+'/Studio.html').href)
await p.waitForFunction(()=>window.preview)
const result=await p.evaluate(async()=>{
 const r=preview.renderer,gl=r.getContext(),ext=gl.getExtension('WEBGL_debug_renderer_info')
 let frames=[],orig=r.render.bind(r)
 r.render=(...args)=>{orig(...args);frames.push(performance.now())}
 const wait=ms=>new Promise(resolve=>setTimeout(resolve,ms))
 const out={renderer:gl.getParameter(ext.UNMASKED_RENDERER_WEBGL),canvas:[gl.drawingBufferWidth,gl.drawingBufferHeight],modes:{}}
 for(let option of document.querySelector('#fps').options){
 option.selected=true;document.querySelector('#fps').dispatchEvent(new Event('change'))
 await wait(800);frames=[];let start=performance.now();await wait(5000);let span=performance.now()-start
 const times=frames.slice(1).map((v,i)=>v-frames[i]).sort((a,b)=>a-b)
 out.modes[option.value]={frames:frames.length,ms:span,fps:frames.length*1000/span,p95:times[Math.floor(.95*times.length)]??null}
 }
 return out
})
fs.writeFileSync('performance.json',JSON.stringify(result,null,2))
}finally{await b.close()}
})()

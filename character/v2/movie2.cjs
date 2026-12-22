const {chromium}=require('playwright'),fs=require('fs'),{spawn}=require('child_process'),{once}=require('events')
;(async()=>{
let b=await chromium.launch({channel:'msedge'})
try{
const p=await b.newPage({viewport:{width:2214,height:1080}})
await p.goto(require('url').pathToFileURL(process.cwd()+'/Studio-V2.html').href)
await p.waitForFunction(()=>window.qa)
await p.evaluate(()=>{qa.freeze();qa.renderer.setClearColor(0x211e31,1);if(qa.failed.length||qa.renderer.domElement.width!==1920)throw Error('load')})
const ff=spawn(process.env.FFMPEG||'ffmpeg',['-hide_banner','-loglevel','error','-y','-f','image2pipe','-framerate','60','-vcodec','mjpeg','-i','-','-an','-vcodec','libx264','-preset','veryfast','-crf','16','-pix_fmt','yuv420p','-movflags','+faststart','Aurora-V2.mp4'],{stdio:['pipe','ignore','inherit']})
const end=once(ff,'close')
for(let i=0;i<1080;i++){
 const data=await p.evaluate(i=>{
 const t=i/60,ease=x=>.5-.5*Math.cos(Math.PI*Math.min(1,Math.max(0,x)))
 const zoom=ease((t-6.2)/2.3)-ease((t-12.5)/2)
 const d=4.05-3.33*zoom,y=.84+.72*zoom
 const a=2*Math.PI*ease((t-.3)/6.7)+.5*ease((t-8.3)/2.7)-.5*ease((t-11)/2.4)-.64*ease((t-14)/3.3)
 qa.view(y,d*Math.cos(a),d*Math.sin(a))
 if(i===885)qa.outfit('Casual')
 if(i===1040)qa.outfit('Original')
 document.getElementById('smile').value=ease((t-8.3)/.8)-ease((t-10)/.75)
 document.getElementById('thought').value=ease((t-10)/1.2)-ease((t-12)/.65)
 document.getElementById('eyes').value=.085*(ease((t-10)/1.2)-ease((t-12)/.65))
 qa.render()
 return qa.renderer.domElement.toDataURL('image/jpeg',.965).split(',')[1]
 },i)
 if(!ff.stdin.write(Buffer.from(data,'base64')))await once(ff.stdin,'drain')
 if(!(i%120))console.log(i)
}
ff.stdin.end();if((await end)[0]!==0)throw Error('encoding')
}finally{await b.close()}
})()

const {chromium}=require('playwright'),fs=require('fs')
;(async()=>{
let b=await chromium.launch({channel:'msedge',args:['--enable-unsafe-swiftshader']})
try{
const p=await b.newPage({viewport:{width:1014,height:810}})
await p.goto(require('url').pathToFileURL(process.cwd()+'/Studio.html').href)
await p.waitForFunction(()=>window.preview)
await p.evaluate(()=>{preview.freeze();preview.renderer.setClearColor(0x211e31,1)})
fs.mkdirSync('frames',{recursive:true})
for(let i=0;i<432;i++){
 const data=await p.evaluate(i=>{
 const t=i/24, ease=x=>.5-.5*Math.cos(Math.PI*Math.min(1,Math.max(0,x)))
 const zoom=ease((t-3)/3)-ease((t-12)/3)
 const d=4.05-3.1*zoom,y=.84+.682*zoom
 const a=.42*Math.sin(t*.62)+2*Math.PI*ease((t-14)/4)
 preview.view(y,d*Math.cos(a),d*Math.sin(a))
 const item={0:['greet_wave','friendly'],78:['idle_breathing','neutral'],145:['listen_nod','happy'],192:['think_short','thinking'],258:['listen_head_tilt','playful'],317:['speak_explain','confident'],390:['idle_breathing','friendly']}[i]
 if(item){preview.play(item[0],i===0?0:.42);document.querySelector('#mood').value=item[1]}
 preview.frame(1/24)
 return document.querySelector('canvas').toDataURL('image/jpeg',.96).split(',')[1]
 },i)
 fs.writeFileSync('frames/'+String(i).padStart(4,'0')+'.jpg',Buffer.from(data,'base64'))
 if(i%48===0)console.log(i)
}
}finally{await b.close()}
})()

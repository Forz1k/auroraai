const {chromium}=require('playwright'),fs=require('fs')
;(async()=>{
let b=await chromium.launch({channel:'msedge',args:['--enable-unsafe-swiftshader']})
try{
let p=await b.newPage({viewport:{width:930,height:740}})
p.on('pageerror',e=>console.log(e.message));p.on('console',m=>{if(m.type()==='error')console.log(m.text().slice(0,200))})
await p.goto(require('url').pathToFileURL(process.cwd()+'/Studio.html').href)
await p.waitForFunction(()=>window.preview)
await p.evaluate(()=>preview.freeze())
async function shot(name,view,clip='idle_breathing',mood='neutral',time=0){
let data=await p.evaluate(([v,c,m,t])=>{preview.view(...v);preview.play(c,0);document.querySelector('#mood').value=m;preview.frame(t);return document.querySelector('canvas').toDataURL().split(',')[1]},[view,clip,mood,time])
fs.writeFileSync(name+'.png',Buffer.from(data,'base64'))
}
await shot('front',[]);await shot('face',[1.54,.87]);await shot('wave',[1.23,2.1],'greet_wave','friendly',1.5)
await shot('side',[.84,0,4.05]);await shot('left',[.84,0,-4.05]);await shot('rear',[.84,-4.05]);await shot('smile',[1.54,.87],'idle_breathing','joyful')
await p.screenshot({path:'studio.png'})
}finally{await b.close()}
})()

const {chromium}=require('playwright'),fs=require('fs')
;(async()=>{
let b=await chromium.launch({channel:'msedge'})
try{
const p=await b.newPage({viewport:{width:974,height:760}})
p.on('pageerror',e=>console.log(e.message.slice(0,200)));p.on('console',m=>{if(m.type()==='error')console.log(m.text().slice(0,200))})
await p.goto(require('url').pathToFileURL(process.cwd()+'/Studio-V2.html').href)
await p.waitForFunction(()=>window.qa,null,{timeout:15000})
console.log(await p.evaluate(()=>{qa.freeze();qa.renderer.setClearColor(0x28253a,1);return [qa.failed,qa.ms,Object.keys(qa.parts)]}))
for(const [name,y,d,a] of [['face',1.56,.72,0],['front',.84,4.05,0],['angle',1.56,.75,.66],['side',.84,4.05,1.57],['rear',.84,4.05,3.14159],['profile',1.56,.74,1.57],['eyes',1.566,.315,0],['lips',1.506,.266,0],['hair',1.63,.536,.3],['smile',1.56,.72,0],['thinking',1.56,.72,.44],['casual',.84,4.05,0],['base',.84,4.05,0],['bone',.84,4.05,0],['wire',1.56,.72,0],['v1',1.56,.72,0]]){
const data=await p.evaluate(([name,y,d,a])=>{document.querySelector('#smile').value=name==='smile'?1:0;document.querySelector('#thought').value=name==='thinking'?1:0;if(['base','bone','wire','v1'].includes(name))qa.mode(name);if(name==='casual')qa.outfit('Casual');qa.view(y,d*Math.cos(a),d*Math.sin(a));qa.render();return qa.renderer.domElement.toDataURL().split(',')[1]},[name,y,d,a])
fs.writeFileSync(name+'.png',Buffer.from(data,'base64'))
}
}finally{await b.close()}
})()

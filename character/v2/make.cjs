const fs=require('fs'),read=p=>fs.readFileSync(p)
const packs={}
for(let [k,path] of Object.entries({Base:'Aurora_Base',V1:'../Aurora',Original:'Outfit_Original',Casual:'Outfit_Casual',Hair:'Aurora_Hair_Original'})){
 const data=read(path+'.glb')
 packs[k]={data:data.toString('base64'),hash:require('crypto').createHash('sha256').update(data).digest('hex')}
}
const js=require('esbuild').buildSync({entryPoints:['studio2.js'],nodePaths:process.env.NODE_PATH?[process.env.NODE_PATH]:[],bundle:true,minify:true,write:false}).outputFiles[0].text
const ui=read('ui.html').toString().split('<hr>')[0]+read('controls.html')
fs.writeFileSync('Studio-V2.html',ui.replace('CONCEPT',fs.existsSync('../concept.webp')?read('../concept.webp').toString('base64'):'').replace('APP_JS',()=>js.replace('EMBEDDED_PACKS',()=>JSON.stringify(packs))))

const fs=require('fs'),read=p=>fs.readFileSync(p)
const js=require('esbuild').buildSync({entryPoints:['studio.js'],nodePaths:process.env.NODE_PATH?[process.env.NODE_PATH]:[],bundle:true,minify:true,write:false}).outputFiles[0].text
fs.writeFileSync('Studio.html',read('index.html').toString().replace('CONCEPT',fs.existsSync('concept.webp')?read('concept.webp').toString('base64'):'').replace('APP_JS',()=>js.replace('MODEL_BYTES',read('Aurora.glb').toString('base64'))))
require('gltf-validator').validateBytes(read('Aurora.glb'),{maxIssues:3000}).then(r=>{fs.writeFileSync('validation.json',JSON.stringify(r,null,2));console.log(r.issues.numErrors,r.issues.numWarnings,r.issues.messages.slice(0,2))})

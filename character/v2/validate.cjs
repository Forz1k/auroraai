const fs=require('fs'),assert=require('node:assert')
;(async()=>{
let result={}
for(const name of ['Aurora_Base','Aurora_Hair_Original','Outfit_Original','Outfit_Casual']){
 const data=fs.readFileSync(name+'.glb')
 const v=await require('gltf-validator').validateBytes(data,{maxIssues:4000})
 const gltf=JSON.parse(data.subarray(20,20+data.readUInt32LE(12)))
 assert(gltf.skins[0].joints.length===59)
 assert.equal(v.issues.numErrors+v.issues.numWarnings,0)
 result[name]={version:v.validatorVersion,errors:v.issues.numErrors,warnings:v.issues.numWarnings,infos:v.issues.numInfos,triangles:v.info.totalTriangleCount,meshes:gltf.meshes.map(m=>m.name),sha256:require('crypto').createHash('sha256').update(data).digest('hex')}
}
fs.writeFileSync('validation.json',JSON.stringify(result,null,2))
})()

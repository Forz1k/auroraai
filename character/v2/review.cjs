const {chromium}=require('playwright'),fs=require('fs')
;(async()=>{
let b=await chromium.launch({channel:'msedge'})
try{
const p=await b.newPage({viewport:{width:1512,height:704}})
let images=['../concept.webp','v1.png','face.png'].map((n,i)=>'<section><h2>'+['Эталон','V1','V2'][i]+'</h2><div><img src="data:image/'+(i?'png':'webp')+';base64,'+fs.readFileSync(n).toString('base64')+'"></div></section>')
await p.setContent('<style>body{background:#12121b;color:#f4f4fa;margin:28px 34px;font:16px Arial,sans-serif}header{font-size:23px;letter-spacing:3px}main{display:flex;gap:16px}h2{font-weight:500;font-size:19px;color:#c9b8ff}section{width:470px}div{height:525px;overflow:hidden}img{width:100%}section:first-child img{width:1530px;transform:translate(-175px,-8px)}footer{margin-top:16px;color:#c9cfdd}</style><header>Λ &nbsp; AURORA &nbsp; / &nbsp; VISUAL QA</header><main>'+images.join('')+'</main><footer>Слева фрагмент утверждённого листа. Для V1 и V2 использованы одна камера и одинаковые источники света в Studio.</footer>')
await p.screenshot({path:'Aurora-V2-Comparison.png'})
}finally{await b.close()}
})()

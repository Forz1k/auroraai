import urllib.request as u, zipfile,io,concurrent.futures as cf
url='https://files.makehumancommunity.org/asset_packs/makehuman_system_assets/makehuman_system_assets_cc0.zip'
def read(i,j):
 for host in ['files','files2','files']:
  try:
   with u.urlopen(u.Request(url.replace('files.',host+'.'),headers={'Range':f'bytes={i}-{j}'}),timeout=23) as r:
    print(r.status,r.headers['content-range'],flush=True)
    if r.status==206:return r.read(),int(r.headers['content-range'].split('/')[-1])
    d=r.read();return d,len(d)
  except Exception as e:print(e,flush=True)
 raise RuntimeError
d,n=read(0,200)
if n!=len(d):
 def chunk(i):return read(i,min(n-1,i+2999999))[0]
 d=b''.join(cf.ThreadPoolExecutor(8).map(chunk,range(0,n,3000000)))
import hashlib
if hashlib.sha256(d).hexdigest()!='b542127a8e25547c7c29c19f2d1d2adb9a664c80396ecd694095dbc8028a0107':raise RuntimeError('Unexpected pack hash')
open('core.zip','wb').write(d)
z=zipfile.ZipFile(io.BytesIO(d));open('names.txt','w').write('\n'.join(z.namelist()))

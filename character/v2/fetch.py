import urllib.request as u,json,re,concurrent.futures as cf
from pathlib import Path
src=Path('source');src.mkdir(exist_ok=True)
def get(pair):
 name,url=pair
 if Path(name).name!=name or not url.startswith('https://raw.githubusercontent.com/makehumancommunity/'):raise ValueError(name)
 if (src/name).exists():return
 for _ in range(3):
  try:
   data=u.urlopen(url,timeout=25).read();(src/name).write_bytes(data);return
  except Exception as e:err=e
 print(name,err)
files=json.load(open('sources.json'))
list(cf.ThreadPoolExecutor(7).map(get,files.items()))
import hashlib
for name,digest in json.load(open('hashes.json')).items():
 if '/' in name or chr(92) in name or hashlib.sha256((src/name).read_bytes()).hexdigest()!=digest:raise ValueError(name)

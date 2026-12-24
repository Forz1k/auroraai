"""Fixed private subprocess bootstrap (passed by Rust with -I -B -S -c).
The only executable source payload comes from Rust include_str!, not dialog text.
No local script path or imports from cwd/user site. Wire data is private pipes."""
import os, sys, json, struct, types
from pathlib import Path
def read_exact(f,n):
    b=f.read(n)
    if len(b)!=n:raise EOFError()
    return b
if sys.version_info[:2]!=(3,12) or struct.calcsize('P')!=8:
    raise RuntimeError('Python 3.12 x64 required')
root=Path(sys.argv[1]).resolve(strict=True)
if Path(sys.base_prefix).resolve(strict=True)!=root or Path(sys.prefix).resolve(strict=True)!=root:
    raise RuntimeError("self-contained interpreter required")
for item in sys.path:
    if not item or not Path(item).resolve().is_relative_to(root):raise RuntimeError("unapproved Python search path")
site=(root/'Lib'/'site-packages').resolve()
if not site.is_relative_to(root):raise RuntimeError("unapproved package root")
sys.path.append(str(site))
# A pinned trusted runtime may print native startup logs; reserve protocol stdout.
wire=os.fdopen(os.dup(1),'wb',buffering=0)
with open(os.devnull,'wb') as sink:
    os.dup2(sink.fileno(),1)
inp=sys.stdin.buffer
n=struct.unpack('<I',read_exact(inp,4))[0]
if not 1<=n<=256*1024:raise RuntimeError("invalid bootstrap size")
bundle=json.loads(read_exact(inp,n).decode('utf-8'))
names=('voice_a','prosody_plan','context_focus_v2','voice_prosody_worker')
if set(bundle)!=set(names)|{'lexicon','speech_hashes'}:raise RuntimeError("invalid embedded source set")
for name in names:
    source=bundle[name]
    if type(source) is not str:raise RuntimeError("invalid source")
    m=types.ModuleType(name);m.__file__='aurora-embedded/'+name+'.py';sys.modules[name]=m
    if name=='voice_a':m._AURORA_LEXICON_TEXT=bundle['lexicon']
    if name=='voice_prosody_worker':m._AURORA_SPEECH_HASHES=bundle['speech_hashes']
    exec(compile(source,m.__file__,'exec'),m.__dict__)
sys.modules['voice_prosody_worker'].run(inp,wire,Path(sys.argv[2]),Path(sys.argv[3]) if sys.argv[3] else None)

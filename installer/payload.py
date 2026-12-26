"""Verify the frozen portable archive before deriving the offline Inno payload; no execution."""
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import sys
import zipfile

CANDIDATE = "V9.1-nvml-receipt"
MARK = b"AuroraAI-Private-Install-V1-ID!!"
BINS = {"aurora-"+s+".exe" for s in ("cli","desktop","listen","voice-studio","approved-voice","sdk-host","sdk-client")}
REQUIRED = BINS | {"README.md", "BUILD_PROVENANCE.json", "start-portable.cmd", "SHA256SUMS.txt",
                   "docs/PRIVATE_INSTALL_V9.md", "docs/LOCAL_SDK_V8.md", "docs/APPROVED_ONE_SHOT_VOICE.md", "notices/CARGO_LICENSE_INVENTORY.json"}
MAX_FILES, MAX_TOTAL, MAX_FILE = 6000, 512*1024**2, 128*1024**2

def sha(data):
    return hashlib.sha256(data).hexdigest()

def filehash(path):
    with open(path,"rb") as f: return hashlib.file_digest(f,"sha256").hexdigest()

def parts(name):
    if not name or len(name)>240 or "\\" in name: raise ValueError("invalid path")
    components=name.split("/")
    for p in components:
        if not re.fullmatch(r"[a-zA-Z0-9 ._+@()-]+",p) or p in {".",".."} or p.endswith(("."," ")) or \
                p.split(".")[0].upper() in {"CON","PRN","AUX","NUL",*(f"COM{x}" for x in range(1,10)),*(f"LPT{x}" for x in range(1,10))}:
            raise ValueError("ambiguous path")
    return components

def stage(archive,receipt_path,commit,tree,dest):
    rec=json.loads(receipt_path.read_text(encoding="utf-8-sig"))
    if not all(re.fullmatch(r"[a-f0-9]{40}",v) for v in (commit,tree)) or rec.get("source_commit")!=commit or rec.get("source_tree")!=tree or \
            rec.get("sha256")!=filehash(archive): raise ValueError("source or portable digest mismatch")
    if dest.exists(): raise ValueError("staging directory must be new")
    with zipfile.ZipFile(archive) as z:
        infos=z.infolist()
        if not 1<=len(infos)<=MAX_FILES or sum(i.file_size for i in infos)>MAX_TOTAL:raise ValueError("size limit")
        files,folded,dirs={},set(),{}
        for i in infos:
            n=i.filename.rstrip("/") if i.is_dir() else i.filename
            pp=parts(n)
            folded_name=n.casefold()
            if folded_name in folded or i.file_size>MAX_FILE or i.flag_bits&1 or i.external_attr&0x400 or \
                stat.S_ISLNK(i.external_attr>>16):raise ValueError("ambiguous ZIP member")
            folded.add(folded_name)
            for x in range(1,len(pp)):
                prefix="/".join(pp[:x]); key=prefix.casefold()
                if dirs.setdefault(key,prefix)!=prefix:raise ValueError("directory alias")
            if i.is_dir():
                if dirs.setdefault(folded_name,n)!=n:raise ValueError("directory alias")
            else:
                if n not in REQUIRED and pp[0] not in {"notices","docs","scripts","models"}:raise ValueError("unapproved top level member")
                files[n]=i
        if any(f.casefold() in dirs for f in files) or not REQUIRED <= set(files): raise ValueError("file/dir conflict or missing product file")
        if files["SHA256SUMS.txt"].file_size>2*1024**2 or files["BUILD_PROVENANCE.json"].file_size>65536:raise ValueError("manifest size")
        manifest=z.read("SHA256SUMS.txt")
        declared={}
        for line in manifest.decode("ascii").splitlines():
            m=re.fullmatch(r"([a-f0-9]{64})  (.+)",line)
            if not m or m[2] in declared:raise ValueError("invalid or duplicate manifest row")
            declared[m[2]]=m[1]
        if set(declared)!=set(files)-{"SHA256SUMS.txt"}:raise ValueError("coverage mismatch")
        src=json.loads(z.read("BUILD_PROVENANCE.json").decode("utf-8-sig"))
        if (src.get("candidate"),src.get("source_commit"),src.get("source_tree"))!=(CANDIDATE,commit,tree):raise ValueError("embedded provenance")
        for name,expected in declared.items():
            with z.open(files[name]) as f:
                if hashlib.file_digest(f,"sha256").hexdigest()!=expected:raise ValueError("member digest")
        # No writes until every member was validated. Never install the portable-mode launcher.
        dest.mkdir()
        installed={}
        for name,expected in declared.items():
            if name=="start-portable.cmd":continue
            path=dest.joinpath(*PurePosixPath(name).parts);path.parent.mkdir(parents=True,exist_ok=True)
            with z.open(files[name]) as f,path.open("xb") as out:shutil.copyfileobj(f,out)
            if filehash(path)!=expected:raise ValueError("stage changed")
            installed[name]=expected
        for n,b in {"PORTABLE_SOURCE_SHA256SUMS.txt":manifest,"AURORA_INSTALLED_V1.id":MARK}.items():
            (dest/n).write_bytes(b);installed[n]=sha(b)
        (dest/"INSTALLED_FILES.sha256").write_text("".join(h+"  "+n+"\n" for n,h in sorted(installed.items())),encoding="ascii")
        return {"source_commit":commit,"source_tree":tree,"portable_sha256":rec["sha256"],"portable_manifest_entries":len(declared),
                "installed_manifest_sha256":filehash(dest/"INSTALLED_FILES.sha256"),"installed_leaves_excluding_manifest":len(installed)}

if __name__=="__main__":
    if len(sys.argv)!=7:raise SystemExit("payload.py ZIP RECEIPT COMMIT TREE NEW_DIR REPORT")
    report=stage(Path(sys.argv[1]),Path(sys.argv[2]),sys.argv[3],sys.argv[4],Path(sys.argv[5]))
    Path(sys.argv[6]).write_text(json.dumps(report,indent=2)+"\n")

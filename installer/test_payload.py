import json
from pathlib import Path
import tempfile
import unittest
import zipfile
import payload

COMMIT="a"*40
TREE="b"*40
class DerivedPayload(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory();self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name);self.archive=self.root/"f.zip";self.dest=self.root/"new";self.receipt=self.root/"r.json"
    def prepare(self, mutate=None, extra=(), provenance=None):
        data={n:b"synthetic; not executable" for n in payload.REQUIRED if n!="SHA256SUMS.txt"}
        data["BUILD_PROVENANCE.json"]=json.dumps(provenance or dict(candidate=payload.CANDIDATE,source_commit=COMMIT,source_tree=TREE)).encode()
        data["SHA256SUMS.txt"]="".join(payload.sha(b)+"  "+n+"\n" for n,b in sorted(data.items())).encode()
        if mutate:mutate(data)
        with zipfile.ZipFile(self.archive,"w") as z:
            for n,b in [*data.items(),*extra]:z.writestr(n,b)
        self.receipt.write_text(json.dumps(dict(source_commit=COMMIT,source_tree=TREE,sha256=payload.filehash(self.archive))))
    def run_stage(self):return payload.stage(self.archive,self.receipt,COMMIT,TREE,self.dest)
    def reject(self):
        with self.assertRaises((ValueError,UnicodeError,zipfile.BadZipFile)):self.run_stage()
        self.assertFalse(self.dest.exists())
    def test_exact_derivation(self):
        self.prepare();r=self.run_stage();self.assertEqual(r["portable_sha256"],payload.filehash(self.archive));self.assertFalse((self.dest/"start-portable.cmd").exists())
        self.assertEqual((self.dest/"AURORA_INSTALLED_V1.id").read_bytes(),payload.MARK)
        for l in (self.dest/"INSTALLED_FILES.sha256").read_text().splitlines():
            h,n=l.split("  ",1);self.assertEqual(h,payload.filehash(self.dest/n))
    def test_exact_engine_banner_and_refusal_of_ambiguous_evidence(self):
        from compiler_receipt import BANNER, MAX_LOG, engine_version
        self.assertEqual(engine_version(b"header\r\n"+BANNER+b"\r\nCompiling...\r\n"),"6.7.1")
        for log in (b"", b"ISCC.exe 6.7.1", b"Compiler engine version: Inno Setup 0.0.0.0",
                    BANNER+b"0", BANNER+b" beta", BANNER+b"\n"+BANNER, b" "+BANNER,
                    BANNER+b"\ncompiler engine version: Inno Setup 6.7.0", b"X"*(MAX_LOG+1)):
            with self.subTest(length=len(log)):
                with self.assertRaises(ValueError):engine_version(log)
    def test_outer_digest(self):
        self.prepare();self.archive.write_bytes(self.archive.read_bytes()+b"x");self.reject()
    def test_wrong_source(self):
        self.prepare(provenance=dict(candidate=payload.CANDIDATE,source_commit="c"*40,source_tree=TREE));self.reject()
    def test_corrupt_leaf(self):
        self.prepare(lambda d:d.__setitem__("aurora-cli.exe",b"changed"));self.reject()
    def test_missing_leaf(self):
        for name in ("aurora-cli.exe","aurora-approved-voice.exe"):
            with self.subTest(name=name):self.prepare(lambda d:d.pop(name));self.reject()
    def test_unmanifested_and_aliases_and_traversal(self):
        for name in ("extra.exe","docs/one.md","docs/../other","docs/LOCAL_sdk_V8.md","docs/CON.txt","notices/x.txt:ads"):
            with self.subTest(name=name):self.prepare(extra=[(name,b"x")]);self.reject()
    def test_duplicate_manifest_row(self):
        self.prepare(lambda d:d.__setitem__("SHA256SUMS.txt",d["SHA256SUMS.txt"]+d["SHA256SUMS.txt"].splitlines(keepends=True)[0]));self.reject()
    def test_installer_is_user_only_and_has_no_run_or_delete_section(self):
        root=Path(__file__).resolve().parents[1]
        s=(root/"installer/aurora-private.iss").read_text().lower()
        for v in ("privilegesrequired=lowest","closeapplications=no","restartapplications=no","architecturesallowed=x64os","lockgate(false)","preparetoinstall","initializeuninstall","usepreviousappdir=no"):
            self.assertIn(v,s)
        for v in ("[run]","[uninstallrun]","[uninstalldelete]","[installdelete]","restartreplace","shellexec","runasoriginaluser","[registry]"):
            self.assertNotIn(v,s)
        bins=list((root/"apps/aurora/src/bin").glob("*.rs"))+[root/"crates/aurora-audio/src/main.rs",root/"crates/aurora-voice/src/main.rs",root/"crates/aurora-voice/src/bin/aurora-approved-voice.rs"]
        self.assertEqual(len(bins),7)
        for p in bins:self.assertIn("aurora_layout::hold_or_exit()",p.read_text(encoding="utf-8"))
if __name__=="__main__":unittest.main()

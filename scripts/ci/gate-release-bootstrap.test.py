"""Offline verifier controls. Run: python3 scripts/ci/gate-release-bootstrap.test.py"""
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

loader=importlib.util.spec_from_file_location("release_gate",Path(__file__).with_name("gate-release-bootstrap.py"))
g=importlib.util.module_from_spec(loader);sys.modules[loader.name]=g;loader.loader.exec_module(g)

def fixture(suffix="tar.gz",payload=b"synthetic fixture", path=None):
    b=io.BytesIO()
    if suffix=="zip":
        with zipfile.ZipFile(b,"w") as z: z.writestr(path or "./bin/gate.exe",payload)
    else:
        with tarfile.open(fileobj=b,mode="w:gz") as t:
            m=tarfile.TarInfo(path or "bin/gate");m.size=len(payload);t.addfile(m,io.BytesIO(payload))
    data=b.getvalue()
    return g.Asset(suffix,len(data),g.sha(data),g.sha(payload)),data

class Tests(unittest.TestCase):
    def test_signed_pin_platform_maps(self):
        self.assertEqual(g.target("macOS","ARM64"),"macos-arm64")
        self.assertEqual(g.target("Windows","AMD64"),"windows-x86_64")
        self.assertEqual(g.target("Linux","X64"),"linux-x86_64")
        with self.assertRaisesRegex(ValueError,"unsupported"): g.target("Windows","ARM64")
        with self.assertRaisesRegex(ValueError,"unsupported"): g.target("Plan9","X64")

    def test_tampered_archive_absent_bytes_wrong_platform_refused(self):
        a,b=fixture()
        alternative=fixture("zip")[1]
        for invalid in (b"",b[:-1]+bytes([b[-1]^1]),alternative):
            with self.subTest(size=len(invalid)),self.assertRaisesRegex(ValueError,"archive digest or size"):
                g.binary(a,invalid)

    def test_wrong_file_refused_and_extracts_only_expected(self):
        a,b=fixture(path="../foreign")
        with self.assertRaisesRegex(ValueError,"one release executable"):g.binary(a,b)
        for fmt in ("tar.gz","zip"):
            a,b=fixture(fmt)
            self.assertEqual(g.binary(a,b),b"synthetic fixture")
        self.assertFalse(g.allowed_url("https://github.com.example.org/a"))
        self.assertFalse(g.allowed_url("https://attacker@github.com/a"))

    def test_version_positive_and_separate_mismatches(self):
        ok={"kind":"gate-version","status":"complete","version":g.VERSION,"commit":g.COMMIT}
        for n,value in (("version","0.6.38"),("commit","0"*40),("status","pass")):
            with patch.object(g.subprocess,"run",return_value=subprocess.CompletedProcess([],0,json.dumps(dict(ok,**{n:value})))) as probe:
                with self.assertRaisesRegex(ValueError,"unexpected released Gate version"):g.verify_version(Path("/tmp/local-fixture"))
                self.assertEqual(probe.call_args.args[0][1:],["version","--json"])
        with patch.object(g.subprocess,"run",return_value=subprocess.CompletedProcess([],0,json.dumps(ok))):
            g.verify_version(Path("/tmp/local-fixture"))

    def test_cache_never_executes_bad_bytes_and_proof_home_never_reused(self):
        a,b=fixture()
        with tempfile.TemporaryDirectory() as td, patch.dict(g.PINS,{"linux-x86_64":a}):
            root=Path(td)
            fetched=[]; probed=[]
            probe=lambda p:probed.append(p.read_bytes())
            fetch=lambda url,size:(fetched.append((url,size)) or b)
            home=g.bootstrap(root,"linux-x86_64",fetch,probe)
            (home/"prior-pass").touch()
            again=g.bootstrap(root,"linux-x86_64",fetch,probe)
            self.assertNotEqual(home,again)
            self.assertFalse(list(again.iterdir()))
            self.assertEqual(len(fetched),1)
            self.assertEqual(probed,[b"synthetic fixture"]*2)
            (root/"gate-bin/gate").write_bytes(b"bad cache")
            with self.assertRaisesRegex(ValueError,"cached release executable"):g.bootstrap(root,"linux-x86_64",fetch,probe)
            self.assertEqual(len(fetched),1)
            self.assertEqual(len(probed),2)

    def test_absent_download_fails_without_executing_or_promoting(self):
        a,b=fixture()
        with tempfile.TemporaryDirectory() as td, patch.dict(g.PINS,{"linux-x86_64":a}):
            root=Path(td)
            with self.assertRaisesRegex(ValueError,"archive digest or size"):
                g.bootstrap(root,"linux-x86_64",lambda *_: b"",lambda *_: self.fail("untrusted executable launched"))
            self.assertFalse((root/"gate-bin/gate").exists())
            self.assertFalse(list(root.glob("gate-home-*")))

    def test_version_probe_failure_does_not_promote(self):
        a,b=fixture()
        with tempfile.TemporaryDirectory() as td, patch.dict(g.PINS,{"linux-x86_64":a}):
            root=Path(td)
            def broken(*_):raise ValueError("bad version")
            with self.assertRaisesRegex(ValueError,"bad version"):
                g.bootstrap(root,"linux-x86_64",lambda *_:b,broken)
            self.assertFalse((root/"gate-bin/gate").exists())
            self.assertFalse(list(root.glob("gate-home-*")))

if __name__=="__main__": unittest.main(verbosity=2)

#!/usr/bin/env python3
"""Stage a reviewed signed release in one disposable Actions job; never install from workspace."""
from dataclasses import dataclass
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import stat
import subprocess
import sys
import tarfile
import tempfile
import urllib.error
import urllib.parse
import urllib.request
import zipfile

VERSION = "0.6.37"
COMMIT = "d0148e024f5fe1fef9de4b15b2cc9bc16ca85891"
BASE = f"https://github.com/bogusyogi/rustright/releases/download/v{VERSION}"
# Provenance of these reviewed pins (from the official release at the exact COMMIT):
# release-manifest.json sha256 2b426008dc198fc247b3475cbcffeea19585e2330e2cb66fde9c98a84e599fcd
# checksums.json sha256 ee4d3296cd5e9e60d822982cd9cfc650a2d35d5aeda30aea47ecb08cf9ae56f2
@dataclass(frozen=True)
class Asset:
    suffix: str
    size: int
    archive_sha: str
    bin_sha: str

PINS = {
    "linux-arm64": Asset("tar.gz", 3697133, "b9d0f4dbd868f3193ec16b35eeace55cefe7877fc87289fa6edf67d1186197f8",
                       "68d20509d8e88e572ac417d70de945809bc527909acf1a8786ef7c5df30a9d9b"),
    "linux-x86_64": Asset("tar.gz", 4054994, "6febed2bb32f631fad0438ca37531829f0070061005c6bf14cfee3a97d12ef6f",
                        "a5e495aa0ed8ddc1535c5a318186741521a94516a03b1bdae67a81a6f25c4985"),
    "macos-arm64": Asset("tar.gz", 3763803, "242aea75833a673b3e49edf023de75bb8096705854e5dcc063bb41dc0b33f1eb",
                        "f2350ac2cc9acca7824aa6716fe96fcb3ffade42bafbb3d37c60aec322c966b7"),
    "macos-x86_64": Asset("tar.gz", 4115595, "790ad6d58fd6b7fa778bb0575a9a48c26920576fb14193e244bb234f37ffa084",
                         "cd1157ee00f90a1d8906689bf85e2c4667b50e579c9ac43b6560f9b165d8a29b"),
    "windows-x86_64": Asset("zip", 4088540, "70caae0e13bd29666f40cec69626aa5e9fa5f4bbe495889619cf27bc73901f98",
                           "8ca1572855863d325ae8ca85fe8e3e5b5721f87c37974ef8bf4d7257aca60fff"),
}
CDN = {"github.com", "release-assets.githubusercontent.com", "objects.githubusercontent.com"}
MAX_BIN = 12_000_000

def need(ok, why):
    if not ok:
        raise ValueError(why)

def sha(data):
    return hashlib.sha256(data).hexdigest()

def name(target, asset):
    return f"rustright-{VERSION}-{target}.{asset.suffix}"

def target(system, machine):
    os_name={"linux":"linux", "darwin":"macos", "macos":"macos", "windows":"windows"}.get(system.lower())
    arch={"x86_64":"x86_64", "amd64":"x86_64", "x64":"x86_64", "aarch64":"arm64", "arm64":"arm64"}.get(machine.lower())
    t=f"{os_name}-{arch}"
    need(t in PINS, f"unsupported release platform {system}/{machine}")
    return t

def allowed_url(url):
    p=urllib.parse.urlsplit(url)
    return (p.scheme=="https" and p.hostname in CDN and p.port in (443,None)
            and p.username is None and p.password is None)

class Redirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        need(allowed_url(newurl),"unapproved release asset redirect")
        return super().redirect_request(req,fp,code,msg,headers,newurl)

def download(url, size):
    need(allowed_url(url),"unapproved release origin")
    opener=urllib.request.build_opener(Redirect())
    req=urllib.request.Request(url,headers={"User-Agent":"RightKit-CI-approved-Gate"})
    with opener.open(req,timeout=25) as r:
        need(r.status==200 and allowed_url(r.url),"asset download is not a successful approved response")
        return r.read(size+1)

def binary(asset, data):
    # Never parse headers from archive bytes that don't match the immutable reviewed release asset.
    need(len(data)==asset.size and sha(data)==asset.archive_sha,"release archive digest or size mismatch")
    if asset.suffix=="zip":
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            members=[m for m in archive.infolist() if m.filename.removeprefix("./")=="bin/gate.exe"]
            need(len(members)==1,"expected one release executable")
            m=members[0]
            mode=(m.external_attr >> 16)
            need(not m.is_dir() and (stat.S_IFMT(mode) in {0,stat.S_IFREG}) and m.file_size<=MAX_BIN,
                 "invalid release ZIP member")
            code=archive.read(m)
    else:
        with tarfile.open(fileobj=io.BytesIO(data),mode="r:gz") as archive:
            members=[m for m in archive.getmembers() if m.name=="bin/gate"]
            need(len(members)==1,"expected one release executable")
            m=members[0]
            need(m.isfile() and m.size<=MAX_BIN,"invalid release tar member")
            code=archive.extractfile(m).read()
    need(sha(code)==asset.bin_sha,"release executable digest mismatch")
    return code

def verify_version(p):
    output=subprocess.run([str(p),"version","--json"],check=True,timeout=12,
                          stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True).stdout
    j=json.loads(output)
    need(j.get("kind")=="gate-version" and j.get("status")=="complete"
         and j.get("version")==VERSION and j.get("commit")==COMMIT,"unexpected released Gate version or commit")

def bootstrap(temp, tgt, fetch=download, probe=verify_version):
    need(temp.is_absolute() and temp.is_dir(),"RUNNER_TEMP must be an absolute existing directory")
    a=PINS[tgt]
    root=temp/"gate-bin"
    root.mkdir(exist_ok=True)
    need(stat.S_ISDIR(root.lstat().st_mode) and not root.is_symlink(),"unexpected Gate cache directory")
    exe=root/("gate.exe" if tgt.startswith("windows-") else "gate")
    source="release"
    try:
        st=exe.lstat()
    except FileNotFoundError:
        st=None
    if st is not None:
        need(stat.S_ISREG(st.st_mode) and not exe.is_symlink() and st.st_size<=MAX_BIN
             and sha(exe.read_bytes())==a.bin_sha,"cached release executable identity mismatch")
        probe(exe)
        source="cache"
    else:
        code=binary(a,fetch(f"{BASE}/{name(tgt,a)}",a.size))
        # Verify version on private staging path before promoting a cold executable into cache.
        with tempfile.TemporaryDirectory(prefix="verified-",dir=root) as td:
            staged=Path(td)/exe.name
            staged.write_bytes(code)
            staged.chmod(0o755)
            probe(staged)
            staged.replace(exe)
    home=Path(tempfile.mkdtemp(prefix=f"gate-home-v{VERSION}-",dir=temp))
    print(f"approved Gate {VERSION} {COMMIT} target={tgt} source={source} archive-sha256={a.archive_sha} executable-sha256={a.bin_sha}",
          file=sys.stderr)
    return home

def main():
    try:
        need(os.environ.get("GITHUB_ACTIONS")=="true","this helper only stages a published executable in Actions")
        declared=target(os.environ["RUNNER_OS"],os.environ["RUNNER_ARCH"])
        actual=target(platform.system(),platform.machine())
        need(declared==actual,"runner platform differs from local process platform")
        home=bootstrap(Path(os.environ["RUNNER_TEMP"]),actual)
        sys.stdout.buffer.write((str(home)+"\n").encode("utf-8"))
    except (OSError,ValueError,KeyError,subprocess.SubprocessError,tarfile.TarError,
            zipfile.BadZipFile,urllib.error.URLError) as error:
        print(f"approved Gate bootstrap refused: {error}",file=sys.stderr)
        sys.exit(1)

if __name__=="__main__":
    main()

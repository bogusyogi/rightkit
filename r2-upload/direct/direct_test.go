package direct

import (
	"archive/tar"
	"archive/zip"
	"bytes"
	"compress/gzip"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/binary"
	"encoding/json"
	"encoding/pem"
	"errors"
	"io"
	"math/big"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"testing"
	"time"
)

const (
	aVersion     = "1.2.3"
	aCommit      = "0123456789abcdef0123456789abcdef01234567"
	aFingerprint = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"
)

func gate(t *testing.T) *Config {
	t.Helper()
	config, err := ReadConfig("testdata/right-direct.json")
	if err != nil {
		t.Fatal(err)
	}
	return config
}

func refused(t *testing.T, err error, because string) {
	t.Helper()
	if err == nil || !strings.Contains(err.Error(), because) {
		t.Errorf("got %v, want an error with %q", err, because)
	}
}

// What was published with Gate 0.6.39 on 25 December 2026. The same archives must give the same files, to the byte: people have saved
// installers that read them.
var published = []struct {
	target, sha256            string
	size                      int
	started, finished, listed string
}{
	{"linux-arm64", "2d6393b05d7ff8a629842ee1dc0ee318ebf9196edae9aadcf4814b6fe5ea3b1c", 3709227, "2026-12-25T14:57:42.318Z", "2026-12-25T14:57:42.318Z", "2026-12-25T14:57:42.318Z"},
	{"linux-x86_64", "391237ef7ddf137dcb48a1268c9a98ad3947469fb115d81d01fbab864d216991", 4069365, "2026-12-25T14:57:41.941Z", "2026-12-25T14:57:41.941Z", "2026-12-25T14:57:41.942Z"},
	{"macos-arm64", "bd382419e2681265cbec675d16ead81e1cf28b6ad67271e8aea63ef5cd6def54", 3779050, "2026-12-25T14:57:41.084Z", "2026-12-25T14:57:41.087Z", "2026-12-25T14:57:41.089Z"},
	{"macos-x86_64", "a8c898fdcc4c193d8eeeb76a963ad6b9acc4666201091439816bed9734fcd1b2", 4131472, "2026-12-25T14:57:41.491Z", "2026-12-25T14:57:41.491Z", "2026-12-25T14:57:41.491Z"},
	{"windows-x86_64", "8dbb7ca2374372b803eaf2238c0858d1b1d351c28deaad762463caaacb974994", 4101796, "2026-12-25T14:57:42.673Z", "2026-12-25T14:57:42.673Z", "2026-12-25T14:57:42.675Z"},
}

func TestTheFilesAreTheOnesPublishedWithGate(t *testing.T) {
	job := &Job{Config: gate(t), Version: "0.6.39", Commit: "429e900d12fb6920118a8ea41d26f1da402faf40"}
	var archives []packed
	when := map[string]moments{}
	for _, p := range published {
		at := func(text string) time.Time {
			parsed, err := time.Parse(time.RFC3339, text)
			if err != nil {
				t.Fatal(err)
			}
			return parsed
		}
		archives = append(archives, packed{p.target, job.Config.archive("0.6.39", p.target), p.sha256, p.size})
		when[p.target] = moments{at(p.started), at(p.finished), at(p.listed)}
	}
	folder := t.TempDir()
	if err := job.writeManifest(folder, archives, func(target string) moments { return when[target] }); err != nil {
		t.Fatal(err)
	}
	if err := job.Config.writeInstallers(folder, "ccca0ecbc2f33f9c28df741774c1cf7b69cf7d10e4ab1795a8a125f49abcb21f"); err != nil {
		t.Fatal(err)
	}
	for name, want := range map[string]string{
		"release-manifest.json": "babcd549cecb615144875aca94662cb4512c48dc662f06dbab7daa2c98321482", // it holds the hash of checksums.json, which holds those of the evidence
		"install.sh":            "6fed4a3390ebe21f05944f53c55ff808f90495c5de293cdfe8c724a013f3256a", // the published one with two comment lines for shellcheck
		"install.ps1":           "fb9b9042ecb3a82f0e769a89f6406c38a6390cf06e4b74a404ad1aa6b6cb89fb", // the published one with its last cleanup moved out of the undoing
	} {
		content, err := os.ReadFile(filepath.Join(folder, name))
		if err != nil {
			t.Fatal(err)
		}
		if got := sum(content); got != want {
			t.Errorf("%s is %s, not the published %s", name, got, want)
		}
	}
}

// A release with a throwaway key. Its programs are one small real program, which answers as Gate does.
type bench struct {
	config *Config
	job    *Job
	key    []byte
}

func newBench(t *testing.T) *bench {
	t.Helper()
	dir := t.TempDir()
	source := filepath.Join(dir, "main.go")
	text := "package main\n\nimport \"os\"\n\nfunc main() { os.Stdout.WriteString(`{\"kind\":\"gate-version\",\"status\":\"complete\"}`) }\n"
	if err := os.WriteFile(source, []byte(text), 0o644); err != nil {
		t.Fatal(err)
	}
	program := filepath.Join(dir, "gate")
	build := exec.Command("go", "build", "-o", program, source)
	build.Env = append(os.Environ(), "GOFLAGS=", "GOWORK=off")
	if out, err := build.CombinedOutput(); err != nil {
		t.Fatalf("%v: %s", err, out)
	}
	content, err := os.ReadFile(program)
	if err != nil {
		t.Fatal(err)
	}
	config := gate(t)
	for target, name := range config.Targets {
		path := filepath.Join(dir, "native", target, name)
		if err := errors.Join(os.MkdirAll(filepath.Dir(path), 0o755), os.WriteFile(path, content, 0o755)); err != nil {
			t.Fatal(err)
		}
	}
	private, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	secret, err := x509.MarshalPKCS8PrivateKey(private)
	if err != nil {
		t.Fatal(err)
	}
	public, err := x509.MarshalPKIXPublicKey(&private.PublicKey)
	if err != nil {
		t.Fatal(err)
	}
	config.Installer.PosixSigners[0].PublicKeyPem = string(pem.EncodeToMemory(&pem.Block{Type: "PUBLIC KEY", Bytes: public}))
	fine := func(string) error { return nil }
	return &bench{config, &Job{Config: config, Version: aVersion, Commit: aCommit, Native: filepath.Join(dir, "native"), Out: filepath.Join(dir, "out"),
		checkWindows: fine, checkMac: fine, catalog: func(_, catalog string) (string, error) {
			return aFingerprint, os.WriteFile(catalog, []byte("a catalog"), 0o644)
		}}, pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: secret})}
}

func (b *bench) sign() error {
	return signRelease(b.config, b.job.Out, bytes.NewReader(b.key), func(string) error { return nil })
}

func (b *bench) made(t *testing.T) *bench {
	t.Helper()
	if err := errors.Join(b.job.Make(), b.sign()); err != nil {
		t.Fatal(err)
	}
	return b
}

func TestAReleaseHasEveryFileAndArchivesAsBefore(t *testing.T) {
	b := newBench(t).made(t)
	entries, err := os.ReadDir(b.job.Out)
	if err != nil {
		t.Fatal(err)
	}
	if len(entries) != 21 {
		t.Errorf("%d files: %v", len(entries), entries)
	}
	z, err := zip.OpenReader(filepath.Join(b.job.Out, "rustright-1.2.3-windows-x86_64.zip"))
	if err != nil {
		t.Fatal(err)
	}
	defer z.Close()
	var names []string
	for _, f := range z.File {
		names = append(names, f.Name)
	}
	if !slices.Equal(names, []string{"./bin/", "./bin/gate.exe"}) {
		t.Errorf("the zip has %q", names)
	}
	file, err := os.Open(filepath.Join(b.job.Out, "rustright-1.2.3-linux-arm64.tar.gz"))
	if err != nil {
		t.Fatal(err)
	}
	defer file.Close()
	g, err := gzip.NewReader(file)
	if err != nil {
		t.Fatal(err)
	}
	names = nil
	for files := tar.NewReader(g); ; {
		header, err := files.Next()
		if errors.Is(err, io.EOF) {
			break
		}
		if err != nil {
			t.Fatal(err)
		}
		if header.Mode != 0o755 || header.Uid != 0 || !header.ModTime.Equal(time.Unix(0, 0)) {
			t.Errorf("%+v", header)
		}
		names = append(names, header.Name)
	}
	if !slices.Equal(names, []string{"bin/", "bin/gate"}) {
		t.Errorf("the tar has %q", names)
	}
	refused(t, b.job.Make(), "exists already")
}

func TestMakeRefusesAProgramThatIsNotReady(t *testing.T) {
	for because, change := range map[string]func(b *bench, windows, mac string) error{
		"no such file": func(_ *bench, _, mac string) error { return os.Remove(mac) },
		"not signed by us": func(b *bench, _, _ string) error {
			b.job.checkWindows = func(string) error { return errors.New("not signed by us") }
			return nil
		},
		"signed by team": func(b *bench, _, _ string) error {
			b.job.checkMac = func(string) error { return errors.New("signed by team") }
			return nil
		},
		"QA control server": func(_ *bench, windows, _ string) error {
			file, err := os.OpenFile(windows, os.O_APPEND|os.O_WRONLY, 0)
			if err != nil {
				return err
			}
			_, err = file.WriteString("RIGHTKIT-QA-CONTROL-" + "SERVER-PRESENT")
			return errors.Join(err, file.Close())
		},
		"private dev entry point": func(_ *bench, _, mac string) error {
			file, err := os.OpenFile(mac, os.O_APPEND|os.O_WRONLY, 0)
			if err != nil {
				return err
			}
			_, err = file.WriteString("RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT")
			return errors.Join(err, file.Close())
		},
		"is not a file or a folder": func(_ *bench, _, mac string) error { return os.Symlink(mac, filepath.Join(filepath.Dir(mac), "link")) },
	} {
		if runtime.GOOS == "windows" && because != "not signed by us" && because != "signed by team" && because != "QA control server" && because != "private dev entry point" {
			continue // Windows words a missing file differently, and a link there needs a right
		}
		t.Run(because, func(t *testing.T) {
			b := newBench(t)
			if err := change(b, filepath.Join(b.job.Native, "windows-x86_64/bin/gate.exe"), filepath.Join(b.job.Native, "macos-arm64/bin/gate")); err != nil {
				t.Fatal(err)
			}
			refused(t, b.job.Make(), because)
			if _, err := os.Lstat(b.job.Out); err == nil {
				t.Error("half a release was left")
			}
		})
	}
}

func TestSignRefusesAnotherReleaseOrKey(t *testing.T) {
	for name, one := range map[string]struct {
		because string
		change  func(b *bench) error
	}{
		"a changed archive": {"is not the file that", func(b *bench) error { return appendTo(b, "rustright-1.2.3-linux-arm64.tar.gz") }},
		"changed evidence":  {"is not the file that", func(b *bench) error { return appendTo(b, "sbom-linux-arm64.cdx.json") }},
		"changed checksums": {"is not the one the manifest names", func(b *bench) error { return appendTo(b, checksumsName) }},
		"another hash in the manifest": {"is not the file that release-manifest.json names", func(b *bench) error {
			path := filepath.Join(b.job.Out, manifestName)
			text, err := os.ReadFile(path)
			if err != nil {
				return err
			}
			archive, err := os.ReadFile(filepath.Join(b.job.Out, "rustright-1.2.3-linux-arm64.tar.gz"))
			if err != nil {
				return err
			}
			changed := bytes.Replace(text, []byte(sum(archive)), []byte(strings.Repeat("0", 64)), 1)
			if bytes.Equal(changed, text) {
				return errors.New("the manifest does not have the archive's hash")
			}
			return os.WriteFile(path, changed, 0o644)
		}},
		"a file too many":    {"does not belong", func(b *bench) error { return os.WriteFile(filepath.Join(b.job.Out, "notes"), nil, 0o644) }},
		"no catalog":         {"has no release-manifest.cat", func(b *bench) error { return os.Remove(filepath.Join(b.job.Out, catalogName)) }},
		"another product":    {"the manifest has", func(b *bench) error { b.config.Product = "other"; return nil }},
		"a key nobody knows": {"none of installer.posixSigners", func(b *bench) error { b.key = newBench(t).key; return nil }},
		"no key":             {"no private key", func(b *bench) error { b.key = nil; return nil }},
	} {
		t.Run(name, func(t *testing.T) {
			b := newBench(t)
			if err := errors.Join(b.job.Make(), one.change(b)); err != nil {
				t.Fatal(err)
			}
			refused(t, b.sign(), one.because)
			if _, err := os.Lstat(filepath.Join(b.job.Out, signatureName)); err == nil {
				t.Error("it was signed")
			}
		})
	}
	b := newBench(t)
	if err := b.job.Make(); err != nil {
		t.Fatal(err)
	}
	refused(t, signRelease(b.config, b.job.Out, bytes.NewReader(b.key), func(string) error { return errors.New("not our Mac program") }), "not our Mac program")
}

func appendTo(b *bench, name string) error {
	path := filepath.Join(b.job.Out, name)
	content, err := os.ReadFile(path)
	return errors.Join(err, os.WriteFile(path, append(content, ' '), 0o644))
}

// The installer as people run it. Only the network and the system's name are stood in for: curl hands out the release's own files, and
// uname says Linux, because a Mac's installer asks Apple about a certificate that a test does not have.
func TestTheInstallerInstallsTheReleaseAndRefusesAChangedOne(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("install.sh is for Macs and Linux")
	}
	machine := map[string]string{"arm64": "arm64", "amd64": "x86_64"}[runtime.GOARCH]
	install := func(t *testing.T, b *bench) (string, string, error) {
		tools, root := t.TempDir(), filepath.Join(t.TempDir(), "root")
		for name, script := range map[string]string{
			"uname": "#!/bin/sh\ncase \"$1\" in -s) echo Linux ;; -m) echo " + machine + " ;; esac\n",
			"curl": "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in https://github.com/bogusyogi/rustright/releases/download/v1.2.3/*) from=\"${a##*/}\" ;; esac; done\n" +
				"while [ $# -gt 0 ]; do case \"$1\" in -o|--output) to=\"$2\" ;; esac; shift; done\n[ -n \"$from\" ] && [ -n \"$to\" ] && cp \"" + b.job.Out + "/$from\" \"$to\"\n",
		} {
			if err := os.WriteFile(filepath.Join(tools, name), []byte(script), 0o755); err != nil {
				t.Fatal(err)
			}
		}
		command := exec.Command("/bin/sh", filepath.Join(b.job.Out, "install.sh"), "--version", aVersion, "--root", root, "--non-interactive")
		command.Env = append(os.Environ(), "PATH="+tools+":"+os.Getenv("PATH"), "GITHUB_TOKEN=")
		out, err := command.CombinedOutput()
		return string(out), filepath.Join(root, "current", "bin", "gate"), err
	}
	good := newBench(t).made(t)
	out, program, err := install(t, good)
	if err != nil {
		t.Fatalf("%v: %s", err, out)
	}
	if said, err := exec.Command(program).Output(); err != nil || !json.Valid(said) {
		t.Errorf("the installed program said %q, %v", said, err)
	}
	for name, because := range map[string]string{
		"rustright-1.2.3-linux-" + machine + ".tar.gz": "checksum mismatch",
		manifestName:  "signature is invalid",
		signatureName: "signature is invalid",
		checksumsName: "not manifest-bound",
		"provenance-linux-" + machine + ".intoto.jsonl": "Provenance checksum mismatch",
		"sbom-linux-" + machine + ".cdx.json":           "SBOM checksum mismatch",
	} {
		t.Run(name, func(t *testing.T) {
			b := newBench(t).made(t)
			path := filepath.Join(b.job.Out, name)
			content, err := os.ReadFile(path)
			if err != nil {
				t.Fatal(err)
			}
			content[len(content)/2] ^= 1
			if err := os.WriteFile(path, content, 0o644); err != nil {
				t.Fatal(err)
			}
			out, program, err := install(t, b)
			if err == nil || !strings.Contains(out, because) {
				t.Errorf("%v: %s", err, out)
			}
			if _, err := os.Lstat(program); err == nil {
				t.Error("it was installed")
			}
		})
	}
}

// What people run on Windows, with the network, the catalog check and the user's saved Path stood in for. The file is really held open,
// from the moment the old version is set aside, so Windows itself refuses the removal.
const windowsHost = `param($Installer, $Release, $Certificate, $Hold)
$ErrorActionPreference = 'Stop'
$global:Signer = New-Object Security.Cryptography.X509Certificates.X509Certificate2 $Certificate
function Invoke-WebRequest($Uri, $OutFile) { Copy-Item -LiteralPath (Join-Path $Release (Split-Path -Leaf $Uri)) -Destination $OutFile }
function Test-FileCatalog($CatalogFilePath, $Path, [switch]$Detailed) { [pscustomobject]@{ Status = 'Valid' } }
function Get-AuthenticodeSignature($FilePath) { [pscustomobject]@{ Status = 'Valid'; SignerCertificate = $global:Signer } }
function Rename-Item($LiteralPath, $NewName) {
  Microsoft.PowerShell.Management\Rename-Item -LiteralPath $LiteralPath -NewName $NewName
  if ($Hold -and $NewName -eq 'current.previous') { $global:Held = [IO.File]::Open($Hold, 'Open', 'Read', 'Read') }
}
& $Installer -Version 1.2.3
`

func TestAWindowsUpdateIsUndoneOnlyWhenItFailed(t *testing.T) {
	if runtime.GOOS != "windows" {
		t.Skip("install.ps1 is for Windows")
	}
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	about := &x509.Certificate{SerialNumber: big.NewInt(1), Subject: pkix.Name{CommonName: strings.TrimPrefix(publisher, "CN=")},
		NotBefore: time.Now().Add(-time.Hour), NotAfter: time.Now().Add(time.Hour)}
	certificate, err := x509.CreateCertificate(rand.Reader, about, about, &key.PublicKey, key)
	if err != nil {
		t.Fatal(err)
	}
	for name, one := range map[string]struct {
		held    string // in the install folder
		broken  bool   // the new program says that it is not well
		because string
	}{
		"nothing in the way":           {"", false, "1.2.3 installed"},
		"the record is held open":      {"integration-journal.json", false, "Could not remove"},
		"the old version is held open": {`current.previous\old.txt`, false, "Could not remove"},
		"the new version is broken":    {"", true, "Health assertion failed"},
	} {
		t.Run(name, func(t *testing.T) {
			b, dir := newBench(t), t.TempDir()
			b.job.catalog = func(_, catalog string) (string, error) {
				return sum(certificate), os.WriteFile(catalog, []byte("a catalog"), 0o644)
			}
			native := filepath.Join(b.job.Native, "windows-x86_64", "bin", "gate.exe")
			program, err := os.ReadFile(native)
			if err != nil {
				t.Fatal(err)
			}
			if one.broken {
				unwell := bytes.ReplaceAll(program, []byte(`"status":"complete"`), []byte(`"status":"unusable"`))
				if bytes.Equal(unwell, program) {
					t.Fatal("the program does not hold its answer")
				}
				if err := os.WriteFile(native, unwell, 0o755); err != nil {
					t.Fatal(err)
				}
			}
			b.made(t)
			installer := filepath.Join(b.job.Out, "install.ps1")
			text, err := os.ReadFile(installer)
			if err != nil {
				t.Fatal(err)
			}
			const saved = "[Environment]::SetEnvironmentVariable('Path', $NewPath, 'User')"
			if bytes.Count(text, []byte(saved)) != 1 {
				t.Fatal("the installer saves the user's Path in another way: this test would change it")
			}
			root := filepath.Join(dir, "RustRight", "release")
			current, hold := filepath.Join(root, "current"), ""
			if one.held != "" {
				hold = filepath.Join(root, one.held)
			}
			host, public := filepath.Join(dir, "host.ps1"), filepath.Join(dir, "signer.cer")
			if err := errors.Join(os.MkdirAll(filepath.Join(current, "bin"), 0o755),
				os.WriteFile(filepath.Join(current, "bin", "gate.exe"), program, 0o755),
				os.WriteFile(filepath.Join(current, "old.txt"), []byte("the old version"), 0o644),
				os.WriteFile(installer, bytes.Replace(text, []byte(saved), []byte("$null = $NewPath"), 1), 0o755),
				os.WriteFile(host, []byte(windowsHost), 0o644), os.WriteFile(public, certificate, 0o644)); err != nil {
				t.Fatal(err)
			}
			command := exec.Command("powershell", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", host, installer, b.job.Out, public, hold)
			command.Env = append(os.Environ(), "LOCALAPPDATA="+dir, "TEMP="+dir, "TMP="+dir)
			said, err := command.CombinedOutput()
			if (err != nil) != one.broken || !strings.Contains(string(said), one.because) {
				t.Errorf("%v: %s", err, said)
			}
			_, gone := os.Stat(filepath.Join(current, "old.txt"))
			if old := gone == nil; old != one.broken {
				t.Errorf("the old version is in place: %v, want %v: %s", old, one.broken, said)
			}
			if now, err := os.ReadFile(filepath.Join(current, "bin", "gate.exe")); err != nil || !bytes.Equal(now, program) {
				t.Errorf("no working program is left: %v: %s", err, said)
			}
		})
	}
}

// signature is a Mach-O signature with the parts that are looked at.
func signature(flags uint32, team string, certificate bool) []byte {
	code := make([]byte, 52)
	for at, value := range map[int]uint32{0: 0xfade0c02, 4: uint32(53 + len(team)), 8: 0x20500, 12: flags, 48: 52} {
		binary.BigEndian.PutUint32(code[at:], value)
	}
	code = append(append(code, team...), 0)
	cms := []byte{0xfa, 0xde, 0x0b, 0x01, 0, 0, 0, 8}
	if certificate {
		cms = append(cms, 1, 2, 3, 4)
		cms[7] = 12
	}
	out := binary.BigEndian.AppendUint32(nil, 0xfade0cc0)
	for _, value := range []uint32{uint32(28 + len(code) + len(cms)), 2, 0, 28, 0x10000, uint32(28 + len(code))} {
		out = binary.BigEndian.AppendUint32(out, value)
	}
	return append(append(out, code...), cms...)
}

func TestWindowsReadsWhoSignedAMacProgram(t *testing.T) {
	good := signature(0x10000, "6KLGD3LLKF", true)
	if err := checkSignature(good, "6KLGD3LLKF"); err != nil {
		t.Error(err)
	}
	refused(t, checkSignature(good, "OTHERTEAM1"), "is signed by team")
	refused(t, checkSignature(signature(0, "6KLGD3LLKF", true), "6KLGD3LLKF"), "hardened runtime")
	refused(t, checkSignature(signature(0x10000, "6KLGD3LLKF", false), "6KLGD3LLKF"), "without a certificate")
	for length := range good { // a cut signature is refused, and stops nothing
		if length < 28+52+4 && checkSignature(good[:length], "6KLGD3LLKF") == nil {
			t.Errorf("accepted its first %d bytes", length)
		}
	}
	unsigned := filepath.Join(t.TempDir(), "main.go")
	if err := os.WriteFile(unsigned, []byte("package main\n\nfunc main() {}\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	for arch, because := range map[string]string{"arm64": "without a certificate", "amd64": "is not signed"} { // Go signs only for arm64, with no certificate
		out := unsigned + arch
		build := exec.Command("go", "build", "-o", out, unsigned)
		build.Env = append(os.Environ(), "GOOS=darwin", "GOARCH="+arch, "CGO_ENABLED=0", "GOFLAGS=", "GOWORK=off")
		if said, err := build.CombinedOutput(); err != nil {
			t.Fatalf("%v: %s", err, said)
		}
		refused(t, signedByTeam(out, "6KLGD3LLKF"), because)
	}
}

func TestSettingsThatWouldBreakAnInstallerAreRefused(t *testing.T) {
	text, err := os.ReadFile("testdata/right-direct.json")
	if err != nil {
		t.Fatal(err)
	}
	for because, change := range map[string][2]string{
		"unknown field":           {`"product"`, `"products": "x", "product"`},
		"repository cannot be":    {`bogusyogi/rustright`, `bogusyogi`},
		"statusArgs cannot be":    {`"--json"`, `"$(id)"`},
		"windowsRoot cannot be":   {`"windowsRoot": "RustRight/release"`, `"windowsRoot": "../release"`},
		"targets cannot have":     {`"linux-arm64"`, `"beos-arm64"`},
		"one program name":        {`"macos-arm64": "bin/gate"`, `"macos-arm64": "bin/other"`},
		"is from 1 to 86400":      {`3600`, `0`},
		"not one public key":      {`BEGIN PUBLIC KEY`, `BEGIN SOMETHING`},
		"macosTeamId cannot be":   {`6KLGD3LLKF`, ``},
		"text after the settings": {"\n}", "\n} {}"},
	} {
		path := filepath.Join(t.TempDir(), "right-direct.json")
		at := strings.LastIndex(string(text), change[0])
		if at < 0 {
			t.Fatalf("the test's settings have no %s", change[0])
		}
		if err := os.WriteFile(path, []byte(string(text[:at])+change[1]+string(text[at+len(change[0]):])), 0o644); err != nil {
			t.Fatal(err)
		}
		_, err := ReadConfig(path)
		refused(t, err, because)
	}
}

// On Windows the catalog is really made. Without the signing account it stays unsigned, and that is refused.
func TestAnUnsignedCatalogIsRefused(t *testing.T) {
	if runtime.GOOS != "windows" {
		t.Skip("catalogs are made on Windows")
	}
	t.Setenv("AZURE_TENANT_ID", "")
	manifest := filepath.Join(t.TempDir(), manifestName)
	if err := os.WriteFile(manifest, []byte("{}\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	catalog := filepath.Join(filepath.Dir(manifest), catalogName)
	if _, err := signCatalog(manifest, catalog); err == nil {
		t.Error("an unsigned catalog was accepted")
	}
	if info, err := os.Stat(catalog); err != nil || info.Size() == 0 {
		t.Errorf("no catalog was made: %v", err)
	}
}

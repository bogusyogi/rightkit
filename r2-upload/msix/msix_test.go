package msix

import (
	"archive/zip"
	"bytes"
	"crypto/sha256"
	"debug/pe"
	"encoding/binary"
	"encoding/json"
	"encoding/xml"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/bogusyogi/rightkit/r2-upload/sign"
)

func write(t *testing.T, path, text string) string {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(text), 0o755); err != nil {
		t.Fatal(err)
	}
	return path
}

// program makes the smallest Windows program that has lists of libraries: those it loads at the start, and those it loads late.
func program(machine, subsystem uint16, early, late []string) string {
	const start = 0x1000
	list := make([]byte, 20*(len(early)+1)+32*(len(late)+1))
	name := func(at int, text string) {
		binary.LittleEndian.PutUint32(list[at:], uint32(start+len(list)))
		list = append(append(list, text...), 0)
	}
	lateAt := 20 * (len(early) + 1)
	for i, text := range early {
		name(20*i+12, text)
	}
	for i, text := range late {
		name(lateAt+32*i+4, text)
	}
	header := pe.OptionalHeader64{Magic: 0x20b, Subsystem: subsystem, NumberOfRvaAndSizes: 16, SectionAlignment: 0x1000, FileAlignment: 0x200}
	header.DataDirectory[pe.IMAGE_DIRECTORY_ENTRY_IMPORT] = pe.DataDirectory{VirtualAddress: start, Size: uint32(lateAt)}
	if late != nil {
		header.DataDirectory[pe.IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT] = pe.DataDirectory{VirtualAddress: uint32(start + lateAt), Size: 32}
	}
	var out bytes.Buffer
	dos := make([]byte, 64)
	copy(dos, "MZ")
	dos[60] = 64
	out.Write(append(dos, "PE\x00\x00"...))
	for _, part := range []any{
		pe.FileHeader{Machine: machine, NumberOfSections: 1, SizeOfOptionalHeader: uint16(binary.Size(header)), Characteristics: 0x22}, header,
		pe.SectionHeader32{Name: [8]uint8{'.', 'i'}, VirtualSize: uint32(len(list)), VirtualAddress: start, SizeOfRawData: uint32(len(list)), PointerToRawData: 0x400},
	} {
		if err := binary.Write(&out, binary.LittleEndian, part); err != nil {
			panic(err)
		}
	}
	out.Write(make([]byte, 0x400-out.Len()))
	out.Write(list)
	return out.String()
}

const (
	x64, arm   = pe.IMAGE_FILE_MACHINE_AMD64, pe.IMAGE_FILE_MACHINE_ARM64
	gui, black = pe.IMAGE_SUBSYSTEM_WINDOWS_GUI, pe.IMAGE_SUBSYSTEM_WINDOWS_CUI
	// A one-dot picture.
	dot = "\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\rIDATx\x9cc\xf8\xcf\xc0\xf0\x1f\x00\x05\x00\x01\xff\x89\x99=\x1d\x00\x00\x00\x00IEND\xaeB`\x82"
)

func settings(change map[string]any) string {
	all := map[string]any{
		"name": "Sample.App", "publisher": "CN=Damned Ventures LLC, O=Damned Ventures LLC, L=new york, S=New York, C=US",
		"publisherDisplayName": "Sample & Sons", "displayName": `The "Sample" <App>`, "version": "1.2.3.0", "architecture": "x64",
		"executable": "Sample.exe", "fileSystemWrite": "disabled", "registryWrite": "enabled", "searchDirs": []string{"runtime"},
		"assets":       map[string]string{"storeLogo": "dot.png", "square150": "dot.png", "square44": "dot.png"},
		"appInstaller": map[string]any{"uri": "https://example.com/Sample.appinstaller", "msixUri": "https://example.com/1.2.3.0/Sample.msix?a=1&b=2", "hoursBetweenUpdateChecks": 8},
	}
	for name, value := range change {
		all[name] = value
	}
	text, err := json.Marshal(all)
	if err != nil {
		panic(err)
	}
	return string(text)
}

func sample(t *testing.T, dir string, change map[string]any) (*Settings, error) {
	write(t, filepath.Join(dir, "dot.png"), dot)
	write(t, filepath.Join(dir, "text.png"), "not a picture")
	return Read(write(t, filepath.Join(dir, "right-msix.json"), settings(change)))
}

func TestSettings(t *testing.T) {
	if _, err := sample(t, t.TempDir(), nil); err != nil {
		t.Fatal(err)
	}
	feed := func(uri, msix string, blocks bool) map[string]any {
		return map[string]any{"appInstaller": map[string]any{"uri": uri, "msixUri": msix, "updateBlocksActivation": blocks}}
	}
	const good, versioned = "https://example.com/a", "https://example.com/1.2.3.0/a.msix"
	for name, change := range map[string]map[string]any{
		"an unknown setting":                    {"virtualisation": "enabled"},
		"three numbers":                         {"version": "1.2.3"},
		"a number that is too large":            {"version": "1.2.3.65536"},
		"another publisher":                     {"publisher": "CN=Somebody Else"},
		"another processor":                     {"architecture": "x86"},
		"a program in a folder":                 {"executable": `bin\Sample.exe`},
		"a name Windows refuses":                {"name": "Sample App"},
		"nothing about where files are written": {"fileSystemWrite": ""},
		"a picture that is none":                {"assets": map[string]string{"storeLogo": "text.png", "square150": "dot.png", "square44": "dot.png"}},
		"an open address":                       feed("http://example.com/a", versioned, false),
		"an address that every version shares":  feed(good, "https://example.com/a.msix", false),
		"a block without a prompt":              feed(good, versioned, true),
	} {
		if _, err := sample(t, t.TempDir(), change); err == nil {
			t.Errorf("%s was accepted", name)
		}
	}
}

// A package that lacks a library installs well, and then the app does not start.
func TestEveryLibraryIsInThePackage(t *testing.T) {
	type files map[string]string
	for name, test := range map[string]struct {
		built, runtime files
		packed         string // what is in the package beside the program, or
		refused        string // a part of the reason why there is none
	}{
		"private entry":                   {built: files{"Sample.exe": program(x64, gui, nil, nil) + "RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT"}, refused: "private dev entry point"},
		"private dependency":              {built: files{"Sample.exe": program(x64, gui, []string{"extra.dll"}, nil)}, runtime: files{"extra.dll": program(x64, gui, nil, nil) + "RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT"}, refused: "private dev entry point"},
		"parts of Windows are not packed": {built: files{"Sample.exe": program(x64, gui, []string{"KERNEL32.dll", "api-ms-win-crt-heap-l1-1-0.dll"}, nil)}},
		"a library's own libraries come along": {
			built:   files{"Sample.exe": program(x64, gui, []string{"one.dll"}, nil)},
			runtime: files{"One.dll": program(x64, gui, []string{"two.dll"}, nil), "two.dll": program(x64, gui, nil, nil), "unused.dll": ""},
			packed:  "One.dll two.dll",
		},
		"one that is loaded late comes along": {
			built:   files{"Sample.exe": program(x64, gui, nil, []string{"late.dll"})},
			runtime: files{"late.dll": program(x64, gui, nil, nil)},
			packed:  "late.dll",
		},
		"one that is missing":              {built: files{"Sample.exe": program(x64, gui, []string{"gone.dll"}, nil)}, refused: "gone.dll"},
		"one that is missing, loaded late": {built: files{"Sample.exe": program(x64, gui, nil, []string{"gone.dll"})}, refused: "gone.dll"},
		"one for another processor": {
			built: files{"Sample.exe": program(x64, gui, nil, nil), "one.dll": program(arm, gui, nil, nil)}, refused: "one.dll is built for arm64"},
		"a console program": {built: files{"Sample.exe": program(x64, black, nil, nil)}, refused: "console"},
		"no program":        {built: files{"other.exe": program(x64, gui, nil, nil)}, refused: "Sample.exe"},
		"a folder":          {built: files{"Sample.exe": program(x64, gui, nil, nil), "deep/file.txt": "text"}, refused: "deep"},
	} {
		t.Run(name, func(t *testing.T) {
			dir := t.TempDir()
			m, err := sample(t, dir, nil)
			if err != nil {
				t.Fatal(err)
			}
			for place, content := range test.built {
				write(t, filepath.Join(dir, "built", place), content)
			}
			for place, content := range test.runtime {
				write(t, filepath.Join(dir, "runtime", place), content)
			}
			root := filepath.Join(dir, "root")
			err = m.Assemble(filepath.Join(dir, "built"), root)
			if test.refused != "" {
				if err == nil || !strings.Contains(err.Error(), test.refused) {
					t.Fatalf("got %v, wanted a refusal about %s", err, test.refused)
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			entries, err := os.ReadDir(root)
			if err != nil {
				t.Fatal(err)
			}
			var packed []string
			for _, entry := range entries {
				if name := entry.Name(); name != "Sample.exe" && name != "Assets" && name != "AppxManifest.xml" {
					packed = append(packed, name)
				}
			}
			if got := strings.Join(packed, " "); got != test.packed {
				t.Errorf("packed %q, wanted %q", got, test.packed)
			}
		})
	}
}

func TestTheTextsForWindowsKeepTheirMeaning(t *testing.T) {
	m, err := sample(t, t.TempDir(), nil)
	if err != nil {
		t.Fatal(err)
	}
	text, err := fill(manifestText, m)
	if err != nil {
		t.Fatal(err)
	}
	var manifest struct {
		Identity struct {
			Publisher string `xml:",attr"`
		}
		Properties struct {
			DisplayName                   string
			FileSystemWriteVirtualization string
		}
		Capabilities struct {
			Capability []struct {
				Name string `xml:",attr"`
			}
		}
	}
	if err := xml.Unmarshal(text, &manifest); err != nil {
		t.Fatalf("%v\n%s", err, text)
	}
	if manifest.Identity.Publisher != m.Publisher || manifest.Properties.DisplayName != m.DisplayName || manifest.Properties.FileSystemWriteVirtualization != "disabled" {
		t.Errorf("the manifest says %+v", manifest)
	}
	// Without the second one Windows ignores that files are to be written where people find them, and removes them with the app.
	if got := manifest.Capabilities.Capability; len(got) != 2 || got[0].Name != "runFullTrust" || got[1].Name != "unvirtualizedResources" {
		t.Errorf("the app may %v", got)
	}
	if text, err = fill(appInstallerText, m); err != nil {
		t.Fatal(err)
	}
	var feed struct {
		MainPackage struct {
			Uri string `xml:",attr"`
		}
	}
	if err := xml.Unmarshal(text, &feed); err != nil || feed.MainPackage.Uri != m.AppInstaller.MsixURI {
		t.Errorf("%v: %s", err, text)
	}
}

// Microsoft's own packer reads the manifest and refuses one that is wrong.
func TestMicrosoftsPackerTakesThePackage(t *testing.T) {
	if runtime.GOOS != "windows" {
		t.Skip("MSIX packages are made on Windows")
	}
	if _, err := sign.MakeAppx(); err != nil {
		t.Skip(err)
	}
	dir := t.TempDir()
	m, err := sample(t, dir, nil)
	if err != nil {
		t.Fatal(err)
	}
	write(t, filepath.Join(dir, "built", "Sample.exe"), program(x64, gui, []string{"kernel32.dll"}, nil))
	out := filepath.Join(dir, "out")
	if err := m.Pack(filepath.Join(dir, "built"), out, false, func(line string) { t.Log(line) }); err != nil {
		t.Fatal(err)
	}
	made, err := zip.OpenReader(filepath.Join(out, "Sample_1.2.3.0_x64.msix"))
	if err != nil {
		t.Fatal(err)
	}
	defer made.Close()
	inside, err := made.Open("Sample.exe")
	if err != nil {
		t.Fatal(err)
	}
	content, err := io.ReadAll(inside)
	if err != nil || string(content) != program(x64, gui, []string{"kernel32.dll"}, nil) {
		t.Errorf("the program in the package is not the one that was built: %v", err)
	}
	for _, name := range []string{"Sample.appinstaller", "msix-seal.json"} {
		if err := sign.MustBeFile(filepath.Join(out, name)); err != nil {
			t.Error(err)
		}
	}
	if err := m.Pack(filepath.Join(dir, "built"), out, false, func(string) {}); err == nil {
		t.Error("a package that is there already was made again")
	}
}

// Apps carry this script and compare its hash, and it was these bytes that finished interrupted updates in the Windows tests.
func TestTheRepairScriptIsTheOneAppsCarry(t *testing.T) {
	if got := fmt.Sprintf("%x", sha256.Sum256(RepairGuard)); got != "64a0cc2ace4e17ccc95b927ca4a1d4bb16176f3079fbd5e830d17f4d19c2474f" {
		t.Errorf("it is %s: test an interrupted update on Windows with it, raise $GuardVersion, and have SwiftRight take it", got)
	}
}

// guard runs script after loading the repair guard's functions and limits, without running the guard itself.
func guard(t *testing.T, script string, args ...string) string {
	t.Helper()
	if runtime.GOOS != "windows" {
		t.Skip("the repair guard runs on Windows")
	}
	dir := t.TempDir()
	load := `$ErrorActionPreference = 'Stop'
$ast = [Management.Automation.Language.Parser]::ParseFile($env:GUARD, [ref]$null, [ref]$null)
foreach ($s in $ast.EndBlock.Statements) {
    if ($s -is [Management.Automation.Language.FunctionDefinitionAst] -or $s.Extent.Text.StartsWith('$Max')) { . ([scriptblock]::Create($s.Extent.Text)) }
}
`
	command := exec.Command("powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", write(t, filepath.Join(dir, "run.ps1"), load+script))
	command.Env = append(os.Environ(), append(args, "GUARD="+write(t, filepath.Join(dir, "guard.ps1"), string(RepairGuard)))...)
	out, err := command.CombinedOutput()
	if err != nil {
		t.Fatalf("%v: %s", err, out)
	}
	return strings.TrimSpace(string(out))
}

func TestTheRepairGuardTakesOnlyPublicHTTPSAddresses(t *testing.T) {
	got := guard(t, `
foreach ($a in '8.8.8.8', '1.1.1.1', '2606:4700::1111', '64:ff9b::8.8.8.8') { if (-not (Test-PublicIpAddress $a)) { "refused public $a" } }
foreach ($a in '0.1.2.3', '10.0.0.1', '100.64.0.1', '127.0.0.1', '169.254.169.254', '172.16.0.1', '192.168.1.1', '224.0.0.1', '255.255.255.255', '::', '::1', 'fe80::1', 'fd00::1', 'ff02::1', '::ffff:10.0.0.1', '::ffff:127.0.0.1', '64:ff9b::10.0.0.1') { if (Test-PublicIpAddress $a) { "took private $a" } }
foreach ($u in 'https://127.0.0.1/a', 'https://10.0.0.1/a', 'https://[::1]/a', 'https://localhost/a', 'https://printer.local/a', 'http://example.com/a') { if (Test-AllowedUri $u) { "took $u" } }
if (-not (Test-AllowedUri 'http://127.0.0.1/a')) { 'refused loopback http' }
if (Test-MsixUri 'http://127.0.0.1/a.msix' 'https://example.com/a') { 'an https feed led to http' }
`)
	if got != "" {
		t.Error(got)
	}
}

// Nothing connects to an address that is refused, whether it was configured or a redirect named it.
func TestTheRepairGuardChecksAnAddressBeforeItConnects(t *testing.T) {
	private, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	var connected atomic.Int32
	go func() {
		for {
			c, err := private.Accept()
			if err != nil {
				return
			}
			connected.Add(1)
			c.Close()
		}
	}()
	t.Cleanup(func() { private.Close() })
	refused := "https://" + private.Addr().String() + "/a"
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/away":
			http.Redirect(w, r, refused, http.StatusFound)
		case "/near":
			http.Redirect(w, r, "/feed", http.StatusFound)
		default:
			io.WriteString(w, `<AppInstaller><MainPackage Name="n" Publisher="p" Version="1" Uri="u"/></AppInstaller>`)
		}
	}))
	t.Cleanup(server.Close)
	got := guard(t, `
foreach ($u in $env:REFUSED, ($env:SERVER + '/away')) { try { [void](Get-FeedInfo $u); "took $u" } catch { if ([string]$_ -notmatch 'disallowed uri') { "$_" } } }
(Get-FeedInfo ($env:SERVER + '/near')).name
$MaxMsixBytes = 10
$dest = $env:GUARD + '.msix'
try { Save-Msix ($env:SERVER + '/feed') $dest; 'took an oversized download' } catch { }
if (Test-Path -LiteralPath $dest) { 'kept a partial download' }
`, "REFUSED="+refused, "SERVER="+server.URL)
	if got != "n" || connected.Load() != 0 {
		t.Errorf("%q, %d connections to the refused address", got, connected.Load())
	}
}

func TestTheRepairGuardBoundsTheManifestItReads(t *testing.T) {
	dir := t.TempDir()
	pack := func(name, manifest string, method uint16) string {
		var out bytes.Buffer
		z := zip.NewWriter(&out)
		w, err := z.CreateHeader(&zip.FileHeader{Name: "AppxManifest.xml", Method: method})
		if err == nil {
			_, err = io.WriteString(w, manifest)
		}
		if err = errors.Join(err, z.Close()); err != nil {
			t.Fatal(err)
		}
		return write(t, filepath.Join(dir, name), out.String())
	}
	const identity = `<Package><Identity Name="n" Publisher="p" Version="1"/></Package>`
	got := guard(t, `
(Get-MsixIdentity (Join-Path $env:PACKS 'good')).name
foreach ($p in 'large', 'dense', 'dtd') { try { [void](Get-MsixIdentity (Join-Path $env:PACKS $p)); "took $p" } catch { } }
`, "PACKS="+dir,
		"A="+pack("good", identity, zip.Deflate),
		"B="+pack("large", identity+"<!--"+strings.Repeat("x", 4<<20)+"-->", zip.Store),
		"C="+pack("dense", identity+"<!--"+strings.Repeat("x", 1<<20)+"-->", zip.Deflate),
		"D="+pack("dtd", `<!DOCTYPE Package []>`+identity, zip.Store))
	if got != "n" {
		t.Error(got)
	}
}

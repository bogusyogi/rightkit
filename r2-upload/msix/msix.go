// Package msix makes a Windows app package of an app that is not made with Tauri, and the file through which Windows updates it.
package msix

import (
	"bytes"
	"crypto/sha256"
	"debug/pe"
	_ "embed"
	"encoding/binary"
	"encoding/json"
	"encoding/xml"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"text/template"
	"time"

	r2upload "github.com/bogusyogi/rightkit/r2-upload"
	"github.com/bogusyogi/rightkit/r2-upload/sign"
)

// Settings is an app's right-msix.json. Its paths are relative to that file.
type Settings struct {
	Name                 string        `json:"name"`      // of the package, as Windows keeps it: letters, digits, "." and "-"
	Publisher            string        `json:"publisher"` // the whole subject of the signing certificate; signtool refuses another
	PublisherDisplayName string        `json:"publisherDisplayName"`
	DisplayName          string        `json:"displayName"`
	Description          string        `json:"description"`
	Version              string        `json:"version"`      // four numbers
	Architecture         string        `json:"architecture"` // x64 or arm64
	Executable           string        `json:"executable"`
	Language             string        `json:"language"`
	MinWindows           string        `json:"minWindows"`
	MaxWindowsTested     string        `json:"maxWindowsTested"`
	Capabilities         []string      `json:"capabilities"`
	FileSystemWrite      string        `json:"fileSystemWrite"` // enabled: Windows keeps what the app writes apart, and removes it with the app
	RegistryWrite        string        `json:"registryWrite"`
	Assets               assets        `json:"assets"`
	SearchDirs           []string      `json:"searchDirs"` // where libraries are taken from that a program needs and its folder does not have
	SystemDlls           []string      `json:"systemDlls"` // parts of Windows that the list below does not have
	AppInstaller         *appInstaller `json:"appInstaller"`
}

type assets struct {
	StoreLogo string `json:"storeLogo"`
	Square150 string `json:"square150"`
	Square44  string `json:"square44"`
}

// appInstaller is the file through which Windows updates the app by itself.
type appInstaller struct {
	URI                       string `json:"uri"`
	MsixURI                   string `json:"msixUri"`
	HoursBetweenChecks        int    `json:"hoursBetweenUpdateChecks"`
	ShowPrompt                bool   `json:"showPrompt"`
	UpdateBlocksActivation    bool   `json:"updateBlocksActivation"`
	NoAutomaticBackgroundTask bool   `json:"noAutomaticBackgroundTask"`
}

var (
	packageName   = regexp.MustCompile(`^[-.A-Za-z0-9]{3,50}$`)
	fourNumbers   = regexp.MustCompile(`^\d+\.\d+\.\d+\.\d+$`)
	flatProgram   = regexp.MustCompile(`(?i)^[^\\/]+\.exe$`)
	programOrDll  = regexp.MustCompile(`(?i)\.(exe|dll)$`)
	windowsAPISet = regexp.MustCompile(`^(api|ext)-ms-win-[a-z0-9-]+-l\d+-\d+-\d+\.dll$`)
	pngStart      = []byte("\x89PNG\r\n\x1a\n")
)

// What is part of every Windows 10 and 11.
var windowsDlls = strings.Fields(`kernel32.dll kernelbase.dll ntdll.dll user32.dll gdi32.dll gdi32full.dll advapi32.dll shell32.dll
	shlwapi.dll ole32.dll oleaut32.dll combase.dll rpcrt4.dll sechost.dll ws2_32.dll wsock32.dll mswsock.dll iphlpapi.dll bcrypt.dll
	bcryptprimitives.dll ncrypt.dll crypt32.dll secur32.dll wintrust.dll userenv.dll version.dll winmm.dll comctl32.dll comdlg32.dll
	imm32.dll uxtheme.dll dwmapi.dll d2d1.dll d3d11.dll d3d12.dll dxgi.dll dwrite.dll dcomp.dll uiautomationcore.dll propsys.dll
	msctf.dll setupapi.dll cfgmgr32.dll shcore.dll powrprof.dll psapi.dll dbghelp.dll wldap32.dll normaliz.dll netapi32.dll winhttp.dll
	wininet.dll ucrtbase.dll msvcrt.dll oleacc.dll avrt.dll mf.dll mfplat.dll dnsapi.dll wtsapi32.dll winspool.drv ntmarta.dll
	dxcore.dll windows.ui.dll cabinet.dll`)

// Read refuses a setting it does not know, and one that would make a package Windows does not install.
func Read(path string) (*Settings, error) {
	text, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	decoder := json.NewDecoder(bytes.NewReader(text))
	decoder.DisallowUnknownFields()
	m := Settings{Language: "en-us", MinWindows: "10.0.19041.0", MaxWindowsTested: "10.0.26100.0"}
	if err := decoder.Decode(&m); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	if err := decoder.Decode(new(any)); !errors.Is(err, io.EOF) {
		return nil, fmt.Errorf("%s: has text after the settings", path)
	}
	if err := m.check(); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	folder, err := filepath.Abs(filepath.Dir(path))
	if err != nil {
		return nil, err
	}
	for _, asset := range []*string{&m.Assets.StoreLogo, &m.Assets.Square150, &m.Assets.Square44} {
		*asset = filepath.Join(folder, *asset)
		content, err := os.ReadFile(*asset)
		if err != nil {
			return nil, fmt.Errorf("%s: assets: %w", path, err)
		}
		if !bytes.HasPrefix(content, pngStart) {
			return nil, fmt.Errorf("%s: assets: %s is not a PNG", path, *asset)
		}
	}
	for i, dir := range m.SearchDirs {
		if dir = os.ExpandEnv(dir); !filepath.IsAbs(dir) {
			dir = filepath.Join(folder, dir)
		}
		m.SearchDirs[i] = dir
	}
	return &m, nil
}

func (m *Settings) check() error {
	switch {
	case !packageName.MatchString(m.Name):
		return fmt.Errorf("name %q is not 3 to 50 letters, digits, dots and dashes", m.Name)
	case !isFourNumbers(m.Version):
		return fmt.Errorf("version %q is not four numbers up to 65535", m.Version)
	case !isFourNumbers(m.MinWindows) || !isFourNumbers(m.MaxWindowsTested):
		return errors.New("minWindows and maxWindowsTested are four numbers")
	case m.Architecture != "x64" && m.Architecture != "arm64":
		return fmt.Errorf("architecture %q is not x64 or arm64", m.Architecture)
	case !strings.Contains(m.Publisher, "CN=Damned Ventures LLC"):
		return fmt.Errorf("publisher %q is not the subject of our certificate", m.Publisher)
	case m.PublisherDisplayName == "" || m.DisplayName == "":
		return errors.New("displayName and publisherDisplayName are needed")
	case !flatProgram.MatchString(m.Executable):
		return fmt.Errorf("executable %q is not the name of an .exe", m.Executable)
	}
	for name, value := range map[string]string{"fileSystemWrite": m.FileSystemWrite, "registryWrite": m.RegistryWrite} {
		if value != "enabled" && value != "disabled" { // the choice decides whether uninstalling removes what people made
			return fmt.Errorf("%s is %q; say enabled or disabled", name, value)
		}
	}
	a := m.AppInstaller
	if a == nil {
		return nil
	}
	for name, value := range map[string]string{"uri": a.URI, "msixUri": a.MsixURI} {
		if place, err := url.Parse(value); err != nil || place.Scheme != "https" || place.Host == "" {
			return fmt.Errorf("appInstaller.%s %q is not an https address", name, value)
		}
	}
	switch place, _ := url.Parse(a.MsixURI); {
	case !strings.Contains(place.Path, m.Version): // Windows repairs an interrupted update from here, so each version keeps its own
		return fmt.Errorf("appInstaller.msixUri does not have the version %s in it", m.Version)
	case a.HoursBetweenChecks < 0 || a.HoursBetweenChecks > 255:
		return errors.New("appInstaller.hoursBetweenUpdateChecks is not 0 to 255")
	case a.UpdateBlocksActivation && !a.ShowPrompt:
		return errors.New("appInstaller.updateBlocksActivation needs showPrompt")
	}
	return nil
}

func isFourNumbers(version string) bool {
	if !fourNumbers.MatchString(version) {
		return false
	}
	for _, part := range strings.Split(version, ".") {
		if _, err := strconv.ParseUint(part, 10, 16); err != nil {
			return false
		}
	}
	return true
}

func escaped(text string) (string, error) {
	var out strings.Builder
	err := xml.EscapeText(&out, []byte(text))
	return out.String(), err
}

func fill(text string, data any) ([]byte, error) {
	t, err := template.New("").Funcs(template.FuncMap{"x": escaped}).Parse(text)
	if err != nil {
		return nil, err
	}
	var out bytes.Buffer
	err = t.Execute(&out, data)
	return out.Bytes(), err
}

const manifestText = `<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
         xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
         xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
         xmlns:desktop6="http://schemas.microsoft.com/appx/manifest/desktop/windows10/6"
         IgnorableNamespaces="uap rescap">
  <Identity Name="{{x .Name}}" Publisher="{{x .Publisher}}" Version="{{.Version}}" ProcessorArchitecture="{{.Architecture}}" />
  <Properties>
    <DisplayName>{{x .DisplayName}}</DisplayName>
    <PublisherDisplayName>{{x .PublisherDisplayName}}</PublisherDisplayName>
    <Logo>Assets\StoreLogo.png</Logo>
    <desktop6:FileSystemWriteVirtualization>{{.FileSystemWrite}}</desktop6:FileSystemWriteVirtualization>
    <desktop6:RegistryWriteVirtualization>{{.RegistryWrite}}</desktop6:RegistryWriteVirtualization>
  </Properties>
  <Dependencies>
    <TargetDeviceFamily Name="Windows.Desktop" MinVersion="{{.MinWindows}}" MaxVersionTested="{{.MaxWindowsTested}}" />
  </Dependencies>
  <Resources><Resource Language="{{x .Language}}" /></Resources>
  <Applications>
    <Application Id="App" Executable="{{x .Executable}}" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements DisplayName="{{x .DisplayName}}" Description="{{x (or .Description .DisplayName)}}" BackgroundColor="transparent"
        Square150x150Logo="Assets\Square150x150Logo.png" Square44x44Logo="Assets\Square44x44Logo.png" />
    </Application>
  </Applications>
  <Capabilities>
    <rescap:Capability Name="runFullTrust" />
{{- if or (eq .FileSystemWrite "disabled") (eq .RegistryWrite "disabled")}}
    <rescap:Capability Name="unvirtualizedResources" />
{{- end}}
{{- range .Capabilities}}
    <Capability Name="{{x .}}" />
{{- end}}
  </Capabilities>
</Package>
`

const appInstallerText = `<?xml version="1.0" encoding="utf-8"?>
<AppInstaller xmlns="http://schemas.microsoft.com/appx/appinstaller/2018" Version="{{.Version}}" Uri="{{x .AppInstaller.URI}}">
  <MainPackage Name="{{x .Name}}" Publisher="{{x .Publisher}}" Version="{{.Version}}" ProcessorArchitecture="{{.Architecture}}" Uri="{{x .AppInstaller.MsixURI}}" />
  <UpdateSettings>
    <OnLaunch HoursBetweenUpdateChecks="{{.AppInstaller.HoursBetweenChecks}}" ShowPrompt="{{.AppInstaller.ShowPrompt}}" UpdateBlocksActivation="{{.AppInstaller.UpdateBlocksActivation}}" />
{{- if not .AppInstaller.NoAutomaticBackgroundTask}}
    <AutomaticBackgroundTask />
{{- end}}
  </UpdateSettings>
</AppInstaller>
`

// Assemble fills root with what goes into the package: the files of from, the libraries they need, the pictures and the manifest.
func (m *Settings) Assemble(from, root string) error {
	entries, err := os.ReadDir(from)
	if err != nil {
		return err
	}
	if err := sign.MustBeFile(filepath.Join(from, m.Executable)); err != nil {
		return err
	}
	have := map[string]bool{}
	var programs []string
	add := func(source, name string) error {
		have[strings.ToLower(name)] = true
		if programOrDll.MatchString(name) {
			programs = append(programs, name)
		}
		return copyFile(source, filepath.Join(root, name))
	}
	for _, entry := range entries {
		if !entry.Type().IsRegular() {
			return fmt.Errorf("%s has %s, which is not a file: a package folder is flat", from, entry.Name())
		}
		if err := add(filepath.Join(from, entry.Name()), entry.Name()); err != nil {
			return err
		}
	}
	system := map[string]bool{}
	for _, name := range slices.Concat(windowsDlls, m.SystemDlls) {
		system[strings.ToLower(name)] = true
	}
	for i := 0; i < len(programs); i++ { // it grows while libraries are found that need others
		architecture, window, needs, err := importsOf(filepath.Join(root, programs[i]))
		if err != nil {
			return err
		}
		if architecture != m.Architecture {
			return fmt.Errorf("%s is built for %s, and the package is for %s", programs[i], architecture, m.Architecture)
		}
		if programs[i] == m.Executable && !window {
			return fmt.Errorf("%s is a console program, so Windows would open a black window with it", programs[i])
		}
		for _, need := range needs {
			key := strings.ToLower(need)
			if have[key] || system[key] || windowsAPISet.MatchString(key) {
				continue
			}
			source := findLibrary(m.SearchDirs, need)
			if source == "" {
				return fmt.Errorf("%s needs %s, which is not beside it, not in searchDirs, and not known as a part of Windows", programs[i], need)
			}
			if err := add(source, filepath.Base(source)); err != nil {
				return err
			}
		}
	}
	for name, source := range map[string]string{"StoreLogo": m.Assets.StoreLogo, "Square150x150Logo": m.Assets.Square150, "Square44x44Logo": m.Assets.Square44} {
		if err := copyFile(source, filepath.Join(root, "Assets", name+".png")); err != nil {
			return err
		}
	}
	manifest, err := fill(manifestText, m)
	if err != nil {
		return err
	}
	if err := os.WriteFile(filepath.Join(root, "AppxManifest.xml"), manifest, 0o644); err != nil {
		return err
	}
	// Inspect the final dependency closure, including runtime DLLs from outside the build.
	return r2upload.CheckFolderHasNoQACode(root)
}

func copyFile(from, to string) error {
	content, err := os.ReadFile(from)
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(to), 0o755); err != nil {
		return err
	}
	return os.WriteFile(to, content, 0o755)
}

func findLibrary(dirs []string, name string) string {
	for _, dir := range dirs {
		entries, _ := os.ReadDir(dir)
		for _, entry := range entries {
			if strings.EqualFold(entry.Name(), name) && entry.Type().IsRegular() {
				return filepath.Join(dir, entry.Name())
			}
		}
	}
	return ""
}

// importsOf reads which libraries a program needs, those it loads late too. Go's own reader leaves out the late ones, and those that
// are used by number only.
func importsOf(path string) (architecture string, window bool, names []string, err error) {
	file, err := pe.Open(path)
	if err != nil {
		return "", false, nil, fmt.Errorf("%s: %w", filepath.Base(path), err)
	}
	defer file.Close()
	switch file.Machine {
	case pe.IMAGE_FILE_MACHINE_AMD64:
		architecture = "x64"
	case pe.IMAGE_FILE_MACHINE_ARM64:
		architecture = "arm64"
	default:
		return "", false, nil, fmt.Errorf("%s is built for a processor this does not know: %#x", filepath.Base(path), file.Machine)
	}
	header, ok := file.OptionalHeader.(*pe.OptionalHeader64)
	if !ok {
		return "", false, nil, fmt.Errorf("%s is not a 64-bit program", filepath.Base(path))
	}
	broken := fmt.Errorf("%s has a list of libraries that cannot be read", filepath.Base(path))
	at := func(address uint32) []byte {
		for _, section := range file.Sections {
			if address >= section.VirtualAddress && address-section.VirtualAddress < section.Size {
				content, err := section.Data()
				if err != nil || uint32(len(content)) <= address-section.VirtualAddress {
					return nil
				}
				return content[address-section.VirtualAddress:]
			}
		}
		return nil
	}
	for _, list := range []struct{ directory, entry, name int }{{pe.IMAGE_DIRECTORY_ENTRY_IMPORT, 20, 12}, {pe.IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT, 32, 4}} {
		if uint32(list.directory) >= header.NumberOfRvaAndSizes || header.DataDirectory[list.directory].VirtualAddress == 0 {
			continue
		}
		for rest := at(header.DataDirectory[list.directory].VirtualAddress); ; rest = rest[list.entry:] {
			if len(rest) < list.entry {
				return "", false, nil, broken
			}
			address := binary.LittleEndian.Uint32(rest[list.name:])
			if address == 0 {
				break
			}
			name, _, found := bytes.Cut(at(address), []byte{0})
			if !found || len(name) == 0 {
				return "", false, nil, broken
			}
			names = append(names, string(name))
		}
	}
	return architecture, header.Subsystem == pe.IMAGE_SUBSYSTEM_WINDOWS_GUI, names, nil
}

type packedFile struct {
	Name   string `json:"name"`
	Sha256 string `json:"sha256"`
	Size   int64  `json:"sizeBytes"`
}

func packedAs(path, name string) (packedFile, error) {
	content, err := os.ReadFile(path)
	return packedFile{name, fmt.Sprintf("%x", sha256.Sum256(content)), int64(len(content))}, err
}

// Pack makes the package from the folder the app was built in, and puts it in out with a list of all that is in it. Without a
// signature Windows does not install it.
func (m *Settings) Pack(from, out string, signed bool, log func(string)) (err error) {
	if runtime.GOOS != "windows" {
		return errors.New("a Windows package is made on Windows")
	}
	if _, err := os.Lstat(out); !errors.Is(err, fs.ErrNotExist) {
		return fmt.Errorf("%s exists already", out)
	}
	makeappx, err := sign.MakeAppx()
	if err != nil {
		return err
	}
	scratch, err := os.MkdirTemp("", "right-package-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(scratch)
	root := filepath.Join(scratch, "root")
	if err := m.Assemble(from, root); err != nil {
		return err
	}
	if signed {
		if err := signAll(root, log); err != nil {
			return err
		}
	}
	name := fmt.Sprintf("%s_%s_%s.msix", strings.TrimSuffix(m.Executable, filepath.Ext(m.Executable)), m.Version, m.Architecture)
	if err := os.MkdirAll(out, 0o755); err != nil {
		return err
	}
	defer func() {
		if err != nil {
			err = errors.Join(err, os.RemoveAll(out)) // never half a package
		}
	}()
	file := filepath.Join(out, name)
	log("packing " + name)
	if _, err := sign.Run(10*time.Minute, makeappx, "pack", "/d", root, "/p", file, "/o"); err != nil {
		return err
	}
	if signed {
		if err := sign.WindowsFile(file); err != nil {
			return err
		}
	}
	seal := map[string]any{"schema": 1, "signed": signed,
		"identity": map[string]string{"name": m.Name, "version": m.Version, "publisher": m.Publisher, "architecture": m.Architecture}}
	if seal["msix"], err = packedAs(file, name); err != nil {
		return err
	}
	var payload []packedFile
	if err := filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() {
			return err
		}
		inside, err := filepath.Rel(root, path)
		if err != nil {
			return err
		}
		one, err := packedAs(path, filepath.ToSlash(inside))
		payload = append(payload, one)
		return err
	}); err != nil {
		return err
	}
	seal["payload"] = payload
	if m.AppInstaller != nil {
		text, err := fill(appInstallerText, m)
		if err != nil {
			return err
		}
		name := strings.TrimSuffix(m.Executable, filepath.Ext(m.Executable)) + ".appinstaller"
		if err := os.WriteFile(filepath.Join(out, name), text, 0o644); err != nil {
			return err
		}
		if seal["appInstaller"], err = packedAs(filepath.Join(out, name), name); err != nil {
			return err
		}
	}
	text, err := json.MarshalIndent(seal, "", "  ")
	if err != nil {
		return err
	}
	return os.WriteFile(filepath.Join(out, "msix-seal.json"), append(text, '\n'), 0o644)
}

// RepairGuard is the script with which an app has Windows finish an update that was interrupted. The app carries it, and installs it
// outside its package, where an unfinished update cannot remove it.
//
//go:embed msix-repair-guard.ps1
var RepairGuard []byte

// signAll signs the libraries before the programs that load them.
func signAll(root string, log func(string)) error {
	entries, err := os.ReadDir(root)
	if err != nil {
		return err
	}
	for _, kind := range []string{".dll", ".exe"} {
		for _, entry := range entries {
			if !strings.EqualFold(filepath.Ext(entry.Name()), kind) {
				continue
			}
			log("signing " + entry.Name())
			if err := sign.WindowsFile(filepath.Join(root, entry.Name())); err != nil {
				return err
			}
		}
	}
	return nil
}

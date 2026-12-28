package main

import (
	"bytes"
	"image"
	"image/png"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

const manifest = `<?xml version="1.0" encoding="utf-8"?>
<Package IgnorableNamespaces="uap uap10" xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10" xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10" xmlns:uap10="http://schemas.microsoft.com/appx/manifest/uap/windows10/10" xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities">
  <Identity Name="Example.Small" Publisher="CN=Example" Version="0.0.1.0" ProcessorArchitecture="neutral" />
  <Properties><DisplayName>Small</DisplayName><PublisherDisplayName>Example</PublisherDisplayName><Logo>Assets\Logo.png</Logo><uap10:AllowExternalContent>true</uap10:AllowExternalContent></Properties>
  <Resources><Resource Language="en-us" /></Resources>
  <Dependencies><TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.19041.0" MaxVersionTested="10.0.26100.0" /></Dependencies>
  <Capabilities><rescap:Capability Name="runFullTrust" /></Capabilities>
  <Applications><Application Id="Small" Executable="small.exe" uap10:TrustLevel="mediumIL" uap10:RuntimeBehavior="win32App">
    <uap:VisualElements AppListEntry="none" DisplayName="Small" Description="Small" BackgroundColor="transparent" Square150x150Logo="Assets\Logo.png" Square44x44Logo="Assets\Icon.png" />
  </Application></Applications>
</Package>`

func TestStampsTheVersion(t *testing.T) {
	got, err := stamp(manifest, "1.2.3")
	if err != nil || !strings.Contains(got, `Version="1.2.3.0" ProcessorArchitecture`) || !strings.Contains(got, `<?xml version="1.0"`) || !strings.Contains(got, `MinVersion="10.0.19041.0"`) {
		t.Errorf("%v\n%s", err, got)
	}
	for _, version := range []string{"1.2", "1.2.3-rc.1", "1.2.70000", ""} {
		if _, err := stamp(manifest, version); err == nil {
			t.Errorf("version %q was accepted", version)
		}
	}
	if _, err := stamp("<Package/>", "1.2.3"); err == nil {
		t.Error("a manifest without an identity was accepted")
	}
}

// Microsoft's own tools make the package, and it holds and names every logo.
func TestMakesAWindowsIdentity(t *testing.T) {
	if runtime.GOOS != "windows" {
		t.Skip("the package is made on Windows")
	}
	var picture bytes.Buffer
	if err := png.Encode(&picture, image.NewRGBA(image.Rect(0, 0, 44, 44))); err != nil {
		t.Fatal(err)
	}
	app := t.TempDir()
	for name, text := range map[string]string{
		"id/AppxManifest.xml": manifest, "logo.png": picture.String(), "tauri.conf.json": `{"version":"1.2.3"}`,
		"right-stage.json": `{"identity":{"to":"dist/Small.msix","manifest":"id/AppxManifest.xml","version":"tauri.conf.json","copies":"dist/Assets",
			"assets":{"Logo.png":"logo.png","Icon.png":"logo.png","Icon.targetsize-16_altform-unplated.png":"logo.png"}}}`,
	} {
		path := filepath.Join(app, filepath.FromSlash(name))
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	if err := (stager{system: "windows"}).run(filepath.Join(app, "right-stage.json")); err != nil {
		t.Fatal(err)
	}
	if read(t, filepath.Join(app, "dist", "Assets", "Icon.targetsize-16_altform-unplated.png")) != picture.String() {
		t.Error("the installer's copy of a logo is wrong")
	}
	if made, err := os.Stat(filepath.Join(app, "dist", "Small.msix")); err != nil || made.Size() == 0 {
		t.Errorf("no package: %v", err)
	}
}

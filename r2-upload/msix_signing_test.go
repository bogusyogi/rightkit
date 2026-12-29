package r2upload

import (
	"archive/zip"
	"bytes"
	"encoding/binary"
	"hash/crc32"
	"image"
	"image/color"
	"image/png"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// Exact AppxManifest.xml from Ward (origin/lane/l6-windows:packaging/windows/AppxManifest.xml).
const wardIdentityManifest = `<?xml version="1.0" encoding="utf-8"?>
<!--
  Ward's Windows identity package: a signed MSIX that holds no program. It is registered over Ward's install folder
  ("packaging with external location") by the NSIS installer, and gives ward-passkey-provider.exe the package identity
  the passkey plugin registration needs, plus the COM server the OS starts for passkey requests.

  right-stage packs it (right-stage.root.json), stamping the app's version over 0.0.0.0. passkey-hooks.nsh signs and
  registers it. Name, Publisher and Application Id must stay equal to ward-passkey-provider.exe.manifest, and the class
  id to ward_win_passkey::CLSID_TEXT (crates/win-passkey/tests/packaging.rs checks both). Publisher must be, character
  for character, the subject of the certificate that signs the package.

  There is deliberately no app execution alias: it put the provider's switches on every program's PATH (finding S24).

  Sources:
    https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/grant-identity-to-nonpackaged-apps
    https://github.com/microsoft/Windows-classic-samples/blob/main/Samples/PasskeyManager/cpp/Package.appxmanifest
  Nothing here has been packaged, signed or installed.
-->
<Package
  xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
  xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
  xmlns:uap10="http://schemas.microsoft.com/appx/manifest/uap/windows10/10"
  xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
  xmlns:com="http://schemas.microsoft.com/appx/manifest/com/windows10"
  IgnorableNamespaces="uap uap10 rescap com">

  <Identity
    Name="OrthicLabs.Ward"
    Publisher="CN=Damned Ventures LLC, O=Damned Ventures LLC, L=new york, S=New York, C=US"
    Version="0.0.0.0"
    ProcessorArchitecture="neutral" />

  <Properties>
    <DisplayName>Ward</DisplayName>
    <PublisherDisplayName>Rotten Hand LLC d/b/a Orthic Labs</PublisherDisplayName>
    <Logo>Assets\WardStoreLogo.png</Logo>
    <uap10:AllowExternalContent>true</uap10:AllowExternalContent>
  </Properties>

  <!-- Installs on any build with external-location packages. The plugin API needs 26100.6725; older builds get a
       plain "unsupported" from the provider, not a failed install. -->
  <Dependencies>
    <TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.19041.0" MaxVersionTested="10.0.26100.6725" />
  </Dependencies>

  <Resources>
    <Resource Language="en-us" />
  </Resources>

  <Capabilities>
    <rescap:Capability Name="runFullTrust" />
    <rescap:Capability Name="unvirtualizedResources" />
  </Capabilities>

  <Applications>
    <Application
      Id="WardPasskeyProvider"
      Executable="ward-passkey-provider.exe"
      uap10:TrustLevel="mediumIL"
      uap10:RuntimeBehavior="win32App">
      <uap:VisualElements
        AppListEntry="none"
        DisplayName="Ward passkey provider"
        Description="Saves and uses Ward passkeys through Windows."
        BackgroundColor="transparent"
        Square150x150Logo="Assets\WardSquare150x150Logo.png"
        Square44x44Logo="Assets\WardSquare44x44Logo.png" />
      <Extensions>
        <!-- The COM server Windows starts for passkey requests. -->
        <com:Extension Category="windows.comServer">
          <com:ComServer>
            <com:ExeServer
              Executable="ward-passkey-provider.exe"
              Arguments="-PluginActivated"
              DisplayName="Ward passkey provider">
              <com:Class Id="7c3e9a52-5b1d-4f0e-9a64-3d2b8e1f6c07" DisplayName="Ward passkey provider" />
            </com:ExeServer>
          </com:ComServer>
        </com:Extension>
      </Extensions>
    </Application>
  </Applications>
</Package>
`

const (
	normalAppManifest = `<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
         xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10">
  <Identity Name="OrthicLabs.Sample" Publisher="CN=Damned Ventures LLC" Version="1.0.0.0" ProcessorArchitecture="x64" />
  <Properties>
    <DisplayName>Sample</DisplayName>
    <PublisherDisplayName>Orthic Labs</PublisherDisplayName>
    <Logo>Assets\StoreLogo.png</Logo>
  </Properties>
</Package>`
	sampleBlockMap     = `<?xml version="1.0" encoding="UTF-8" standalone="no"?><BlockMap xmlns="http://schemas.microsoft.com/appx/2010/blockmap" HashMethod="http://www.w3.org/2001/04/xmlenc#sha256"></BlockMap>`
	sampleContentTypes = `<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="png" ContentType="image/png"/><Default Extension="xml" ContentType="application/xml"/></Types>`
)

type zipEntry struct {
	name string
	body []byte
}

func writeMSIX(t *testing.T, name string, entries []zipEntry) string {
	t.Helper()
	var buf bytes.Buffer
	w := zip.NewWriter(&buf)
	for _, e := range entries {
		f, err := w.Create(e.name)
		if err != nil {
			t.Fatal(err)
		}
		if _, err := f.Write(e.body); err != nil {
			t.Fatal(err)
		}
	}
	if err := w.Close(); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(t.TempDir(), name)
	if err := os.WriteFile(path, buf.Bytes(), 0o600); err != nil {
		t.Fatal(err)
	}
	return path
}

func validPNG(t *testing.T, width, height int) []byte {
	t.Helper()
	img := image.NewNRGBA(image.Rect(0, 0, width, height))
	img.Set(0, 0, color.NRGBA{R: 0x20, G: 0x40, B: 0x80, A: 0xff})
	var buf bytes.Buffer
	if err := png.Encode(&buf, img); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

// pngWithTextChunk inserts a valid PNG tEXt chunk immediately before IEND.
func pngWithTextChunk(t *testing.T, keyword, text string) []byte {
	t.Helper()
	base := validPNG(t, 4, 4)
	iend := len(base) - 12
	payload := append(append([]byte(keyword), 0), text...)
	var chunk bytes.Buffer
	var lenBuf [4]byte
	binary.BigEndian.PutUint32(lenBuf[:], uint32(len(payload)))
	chunk.Write(lenBuf[:])
	chunk.WriteString("tEXt")
	chunk.Write(payload)
	var crcBuf [4]byte
	binary.BigEndian.PutUint32(crcBuf[:], crc32.ChecksumIEEE(append([]byte("tEXt"), payload...)))
	chunk.Write(crcBuf[:])
	out := make([]byte, 0, len(base)+chunk.Len())
	out = append(out, base[:iend]...)
	out = append(out, chunk.Bytes()...)
	out = append(out, base[iend:]...)
	return out
}

func cleanPE() []byte {
	return append([]byte("MZ"), make([]byte, 512)...)
}

func wardIdentityEntries(t *testing.T) []zipEntry {
	t.Helper()
	logo := validPNG(t, 44, 44)
	return []zipEntry{
		{"AppxManifest.xml", []byte(wardIdentityManifest)},
		{"AppxBlockMap.xml", []byte(sampleBlockMap)},
		{"[Content_Types].xml", []byte(sampleContentTypes)},
		{"resources.pri", append([]byte("mrm_pri2"), make([]byte, 64)...)},
		{"Assets/WardStoreLogo.png", logo},
		{"Assets/WardSquare150x150Logo.png", validPNG(t, 150, 150)},
		{"Assets/WardSquare44x44Logo.png", logo},
		{`Assets\WardSquare44x44Logo.targetsize-48_altform-unplated.png`, validPNG(t, 48, 48)},
	}
}

func TestCheckWindowsSigningInputAcceptsCleanPEAndMSIX(t *testing.T) {
	// 1. Clean PE executable still passes.
	pePath := filepath.Join(t.TempDir(), "ward-passkey-provider.exe")
	if err := os.WriteFile(pePath, cleanPE(), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := CheckWindowsSigningInput(pePath); err != nil {
		t.Fatalf("clean PE refused: %v", err)
	}

	// 2. Real WardIdentity.msix-equivalent sparse external-location package passes.
	wardPath := writeMSIX(t, "WardIdentity.msix", wardIdentityEntries(t))
	if err := CheckWindowsSigningInput(wardPath); err != nil {
		t.Fatalf("WardIdentity sparse MSIX refused: %v", err)
	}

	// 3. Sparse MSIX without optional resources.pri and with an alternate XML prefix bound to uap10 namespace passes.
	altPrefix := strings.NewReplacer(
		`xmlns:uap10="`, `xmlns:ext="`,
		`uap10:AllowExternalContent>true</uap10:AllowExternalContent`, `ext:AllowExternalContent> true </ext:AllowExternalContent`,
		`uap10:`, `ext:`,
	).Replace(wardIdentityManifest)
	minimalSparse := writeMSIX(t, "MinimalIdentity.msix", []zipEntry{
		{"AppxManifest.xml", []byte(altPrefix)},
		{"Assets/WardStoreLogo.png", validPNG(t, 16, 16)},
	})
	if err := CheckWindowsSigningInput(minimalSparse); err != nil {
		t.Fatalf("minimal sparse MSIX with alternate XML prefix refused: %v", err)
	}

	// 4. Normal app MSIX containing a clean PE passes.
	normalPath := writeMSIX(t, "Sample_1.0.0.0_x64.msix", []zipEntry{
		{"AppxManifest.xml", []byte(normalAppManifest)},
		{"AppxBlockMap.xml", []byte(sampleBlockMap)},
		{"[Content_Types].xml", []byte(sampleContentTypes)},
		{"Sample.exe", cleanPE()},
		{"Assets/StoreLogo.png", validPNG(t, 44, 44)},
	})
	if err := CheckWindowsSigningInput(normalPath); err != nil {
		t.Fatalf("normal clean app MSIX refused: %v", err)
	}
}

func TestCheckWindowsSigningInputRefusesInvalidMSIX(t *testing.T) {
	logo := validPNG(t, 16, 16)
	nestedZipWithPE := zipOf(t, "hidden.exe", cleanPE())
	nestedZipEmpty := zipOf(t, "readme.txt", []byte("hello"))

	wrongNamespaceManifest := strings.Replace(
		wardIdentityManifest,
		`xmlns:uap10="http://schemas.microsoft.com/appx/manifest/uap/windows10/10"`,
		`xmlns:uap10="http://example.com/fake/uap10"`,
		1,
	)
	unboundPrefixManifest := strings.Replace(
		wardIdentityManifest,
		`xmlns:uap10="http://schemas.microsoft.com/appx/manifest/uap/windows10/10"`,
		``,
		1,
	)
	falseAllowManifest := strings.Replace(
		wardIdentityManifest,
		`<uap10:AllowExternalContent>true</uap10:AllowExternalContent>`,
		`<uap10:AllowExternalContent>false</uap10:AllowExternalContent>`,
		1,
	)
	commentedAllowManifest := strings.Replace(
		wardIdentityManifest,
		`<uap10:AllowExternalContent>true</uap10:AllowExternalContent>`,
		`<!-- <uap10:AllowExternalContent>true</uap10:AllowExternalContent> -->`,
		1,
	)
	duplicateAllowManifest := strings.Replace(
		wardIdentityManifest,
		`<uap10:AllowExternalContent>true</uap10:AllowExternalContent>`,
		`<uap10:AllowExternalContent>true</uap10:AllowExternalContent><uap10:AllowExternalContent>false</uap10:AllowExternalContent>`,
		1,
	)
	utf8MarkedManifest := strings.Replace(
		wardIdentityManifest,
		`<DisplayName>Ward</DisplayName>`,
		`<DisplayName>Ward RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT</DisplayName>`,
		1,
	)
	utf16MarkedManifest := append([]byte(wardIdentityManifest), utf16le("RIGHTKIT-QA-CONTROL-SERVER-PRESENT")...)
	sourceMarkedManifest := strings.Replace(
		wardIdentityManifest,
		`<DisplayName>Ward</DisplayName>`,
		`<DisplayName>crates/rightkit-qa/src/lib.rs</DisplayName>`,
		1,
	)
	qaSourcePNG := pngWithTextChunk(t, "Comment", "/registry/src/x/rightkit-qa-host-0.4.1/src/service/mod.rs")
	polyglotPNG := append(append([]byte(nil), logo...), nestedZipWithPE...)

	cases := []struct {
		name    string
		entries []zipEntry
		want    string
	}{
		// 1. Plain .zip renamed to .msix (no AppxManifest.xml)
		{
			name:    "plain zip without manifest",
			entries: []zipEntry{{"readme.txt", []byte("plain zip")}},
			want:    "AppxManifest.xml",
		},
		{
			name:    "plain zip with clean PE but no manifest",
			entries: []zipEntry{{"app.exe", cleanPE()}},
			want:    "AppxManifest.xml",
		},
		// 2. .msix with AppxManifest.xml missing AllowExternalContent (0 executables)
		{
			name: "missing AllowExternalContent",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(normalAppManifest)},
				{"Assets/StoreLogo.png", logo},
			},
			want: "no program",
		},
		// 3. AllowExternalContent in wrong XML namespace, unbound prefix, comment, duplicate, or value false
		{
			name: "AllowExternalContent wrong namespace",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(wrongNamespaceManifest)},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "no program",
		},
		{
			name: "AllowExternalContent unbound prefix",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(unboundPrefixManifest)},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "no program",
		},
		{
			name: "AllowExternalContent value false",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(falseAllowManifest)},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "no program",
		},
		{
			name: "AllowExternalContent inside comment",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(commentedAllowManifest)},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "no program",
		},
		{
			name: "duplicate AllowExternalContent",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(duplicateAllowManifest)},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "duplicate AllowExternalContent",
		},
		// 4. MZ executable disguised as Assets/logo.png (both sparse and non-sparse)
		{
			name: "sparse MZ disguised as Assets/logo.png",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(wardIdentityManifest)},
				{"Assets/logo.png", cleanPE()},
			},
			want: "not a valid PNG",
		},
		{
			name: "non-sparse MZ disguised as Assets/logo.png",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(normalAppManifest)},
				{"Assets/logo.png", cleanPE()},
			},
			want: "not a valid PNG",
		},
		// 5. Nested zip (PK\x03\x04) disguised as Assets/logo.png, and PNG+ZIP polyglot
		{
			name: "nested zip with PE disguised as Assets/logo.png",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(wardIdentityManifest)},
				{"Assets/logo.png", nestedZipWithPE},
			},
			want: "not a valid PNG",
		},
		{
			name: "nested empty zip disguised as Assets/logo.png",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(wardIdentityManifest)},
				{"Assets/logo.png", nestedZipEmpty},
			},
			want: "not a valid PNG",
		},
		{
			name: "PNG with appended zip after IEND",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(wardIdentityManifest)},
				{"Assets/logo.png", polyglotPNG},
			},
			want: "PNG",
		},
		// 6. Sparse MSIX containing an extra .dll
		{
			name: "sparse MSIX with extra dll",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(wardIdentityManifest)},
				{"Assets/WardStoreLogo.png", logo},
				{"helper.dll", cleanPE()},
			},
			want: "disallowed entry",
		},
		// 7. AppxSignature.p7x in both normal and sparse MSIX (including case variants)
		{
			name: "signed normal MSIX with AppxSignature.p7x",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(normalAppManifest)},
				{"Sample.exe", cleanPE()},
				{"AppxSignature.p7x", []byte("PKCXsigned")},
			},
			want: "AppxSignature.p7x",
		},
		{
			name: "signed sparse MSIX with lowercase appxsignature.p7x",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(wardIdentityManifest)},
				{"Assets/WardStoreLogo.png", logo},
				{"appxsignature.p7x", []byte("PKCXsigned")},
			},
			want: "AppxSignature.p7x",
		},
		// 8. Duplicate entries (case-only and slash-normalized) and path traversal / leading slash / empty name
		{
			name: "case-only duplicate AppxManifest.xml",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(wardIdentityManifest)},
				{"appxmanifest.xml", []byte(wardIdentityManifest)},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "duplicate",
		},
		{
			name: "slash-normalized duplicate asset",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(wardIdentityManifest)},
				{`Assets\WardStoreLogo.png`, logo},
				{"assets/WARDSTORELOGO.PNG", logo},
			},
			want: "duplicate",
		},
		{
			name: "dotdot traversal entry",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(wardIdentityManifest)},
				{"Assets/../evil.png", logo},
			},
			want: "unsafe",
		},
		{
			name: "leading forward slash entry",
			entries: []zipEntry{
				{"/AppxManifest.xml", []byte(wardIdentityManifest)},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "unsafe",
		},
		{
			name: "leading backslash entry",
			entries: []zipEntry{
				{`\AppxManifest.xml`, []byte(wardIdentityManifest)},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "unsafe",
		},
		{
			name: "empty entry name",
			entries: []zipEntry{
				{"", []byte("x")},
				{"AppxManifest.xml", []byte(wardIdentityManifest)},
			},
			want: "empty",
		},
		// 9. QA marks (UTF-8 & UTF-16LE) in AppxManifest.xml and qaSource in manifest/asset/pri
		{
			name: "UTF-8 QA mark in AppxManifest.xml",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(utf8MarkedManifest)},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "private dev entry point",
		},
		{
			name: "UTF-16LE QA mark in AppxManifest.xml",
			entries: []zipEntry{
				{"AppxManifest.xml", utf16MarkedManifest},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "QA control server",
		},
		{
			name: "qaSource path in AppxManifest.xml",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(sourceMarkedManifest)},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "compiled from a RightKit QA package",
		},
		{
			name: "qaSource path inside PNG asset",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(wardIdentityManifest)},
				{"Assets/WardStoreLogo.png", qaSourcePNG},
			},
			want: "compiled from a RightKit QA package",
		},
		{
			name: "qaSource path inside resources.pri",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(wardIdentityManifest)},
				{"resources.pri", []byte("mrm_pri2/x/rightkit-control-0.7.0/src/lib.rs")},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "compiled from a RightKit QA package",
		},
		// Additional defense-in-depth checks: bad PRI magic, embedded executable in PRI, DOCTYPE in XML, QA-marked PE in normal MSIX
		{
			name: "resources.pri without mrm_pri2 header",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(wardIdentityManifest)},
				{"resources.pri", cleanPE()},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "mrm_pri2",
		},
		{
			name: "resources.pri with embedded zip magic",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(wardIdentityManifest)},
				{"resources.pri", append([]byte("mrm_pri2\x00\x00"), nestedZipEmpty...)},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "embedded executable or archive",
		},
		{
			name: "DOCTYPE directive in AppxManifest.xml",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(`<?xml version="1.0" encoding="utf-8"?><!DOCTYPE Package []>` + strings.TrimPrefix(wardIdentityManifest, `<?xml version="1.0" encoding="utf-8"?>`))},
				{"Assets/WardStoreLogo.png", logo},
			},
			want: "directives",
		},
		{
			name: "normal MSIX with QA-marked PE",
			entries: []zipEntry{
				{"AppxManifest.xml", []byte(normalAppManifest)},
				{"Sample.exe", append(cleanPE(), "RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT"...)},
			},
			want: "private dev entry point",
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			path := writeMSIX(t, "test.msix", tc.entries)
			refused(t, CheckWindowsSigningInput(path), tc.want)
		})
	}

	// Non-ZIP bytes named .msix (e.g. PE renamed to .msix) must be refused.
	peAsMSIX := filepath.Join(t.TempDir(), "spoof.msix")
	if err := os.WriteFile(peAsMSIX, cleanPE(), 0o600); err != nil {
		t.Fatal(err)
	}
	refused(t, CheckWindowsSigningInput(peAsMSIX), "not a valid MSIX")

	// A plain .zip (not .msix extension) must still be refused as not a Windows executable.
	zipNotMSIX := writeMSIX(t, "archive.zip", wardIdentityEntries(t))
	refused(t, CheckWindowsSigningInput(zipNotMSIX), "not a Windows executable")
}

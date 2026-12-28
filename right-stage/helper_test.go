package main

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

// A real Swift package becomes an app that starts, with its version, resources and profile in place.
func TestBuildsAHelperApp(t *testing.T) {
	if runtime.GOOS != "darwin" {
		t.Skip("helper apps are built on a Mac")
	}
	app := t.TempDir()
	for name, text := range map[string]string{
		"native/Package.swift":             "// swift-tools-version: 5.10\nimport PackageDescription\nlet package = Package(name: \"H\", platforms: [.macOS(.v14)], targets: [.executableTarget(name: \"Small\")])\n",
		"native/Sources/Small/main.swift":  "print(\"it runs\")\n",
		"icons/a.txt":                      "an icon",
		"small.provisionprofile":           "a profile",
		"tauri.conf.json":                  `{"productName":"X","version":"1.2.3"}`,
		"out/Small.app/Contents/left-over": "old",
		"right-stage.json": `{"helpers":[{"to":"out/Small.app","package":"native","product":"Small","archs":["arm64"],"version":"tauri.conf.json",
			"info":{"CFBundleIdentifier":"app.example.small","LSMinimumSystemVersion":"14.0","LSUIElement":true,"CFBundleExecutable":"Renamed"},
			"resources":[{"from":"icons","to":"tray"}],"profile":"small.provisionprofile"}]}`,
	} {
		path := filepath.Join(app, name)
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	if err := (stager{system: "macos"}).run(filepath.Join(app, "right-stage.json")); err != nil {
		t.Fatal(err)
	}
	contents := filepath.Join(app, "out/Small.app/Contents")
	if out, err := exec.Command(filepath.Join(contents, "MacOS/Renamed")).Output(); err != nil || string(out) != "it runs\n" {
		t.Errorf("the helper said %q: %v", out, err)
	}
	if read(t, filepath.Join(contents, "Resources/tray/a.txt")) != "an icon" || read(t, filepath.Join(contents, "embedded.provisionprofile")) != "a profile" {
		t.Error("a resource or the profile is wrong")
	}
	if _, err := os.Stat(filepath.Join(contents, "left-over")); err == nil {
		t.Error("a file of the earlier build is still there")
	}
	text, err := exec.Command("plutil", "-convert", "json", "-o", "-", filepath.Join(contents, "Info.plist")).Output()
	if err != nil {
		t.Fatal(err)
	}
	var info map[string]any
	if err := json.Unmarshal(text, &info); err != nil {
		t.Fatal(err)
	}
	for key, want := range map[string]any{"CFBundleExecutable": "Renamed", "CFBundleName": "Small", "CFBundlePackageType": "APPL", "CFBundleShortVersionString": "1.2.3", "CFBundleVersion": "1.2.3", "CFBundleIdentifier": "app.example.small", "LSUIElement": true} {
		if info[key] != want {
			t.Errorf("%s is %v, not %v", key, info[key], want)
		}
	}
}

func TestRefusesAHelper(t *testing.T) {
	good := `{"to":"o/A.app","package":"p","product":"A","archs":["arm64"],"version":"v.json","info":{"CFBundleIdentifier":"a.b","LSMinimumSystemVersion":"14.0"}}`
	try := func(helper string) error {
		path := filepath.Join(t.TempDir(), "right-stage.json")
		if err := os.WriteFile(path, []byte(`{"helpers":[`+helper+`]}`), 0o644); err != nil {
			t.Fatal(err)
		}
		_, err := readConfig(path)
		return err
	}
	if err := try(good); err != nil {
		t.Fatal(err)
	}
	for name, change := range map[string][2]string{
		"outside":         {`"o/A.app"`, `"../A.app"`},
		"not an app":      {`"o/A.app"`, `"o"`},
		"no arch":         {`["arm64"]`, `[]`},
		"odd product":     {`"product":"A"`, `"product":"--help"`},
		"no identifier":   {`"CFBundleIdentifier":"a.b",`, ``},
		"its own version": {`"CFBundleIdentifier"`, `"CFBundleVersion":"1","CFBundleIdentifier"`},
	} {
		if try(strings.Replace(good, change[0], change[1], 1)) == nil {
			t.Errorf("%s: was accepted", name)
		}
	}
}

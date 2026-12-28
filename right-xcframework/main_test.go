package main

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

const settings = `{"root":"..","crate":"core","targets":["aarch64-apple-ios"],"out":"ios/Core.xcframework","headers":["ios/core.h"],
	"sources":["core/src","ios/core.h"],"optionalSources":["core/extra"],"receipt":{"file":"SOURCE_HASH.json","product":"Core"}}`

func app(t *testing.T, text string) (string, *Config, error) {
	t.Helper()
	root := t.TempDir()
	for name, content := range map[string]string{"core/src/a.rs": "one", "core/src-more": "not listed", "core/src/a/b.rs": "two", "ios/core.h": "three", "ios/core.json": text} {
		path := filepath.Join(root, filepath.FromSlash(name))
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	c, err := readConfig(filepath.Join(root, "ios", "core.json"))
	return root, c, err
}

// The hash is spelled out here, because frameworks already in the apps carry it.
func TestSaysWhetherTheSourcesChanged(t *testing.T) {
	root, c, err := app(t, settings)
	if err != nil {
		t.Fatal(err)
	}
	// "core/src/a" sorts before "core/src/a.rs": names are compared folder by folder.
	want := sha256.Sum256([]byte("\x00\x00\x00\x00\x00\x00\x00\x0fcore/src/a/b.rs\x00\x00\x00\x00\x00\x00\x00\x03two" +
		"\x00\x00\x00\x00\x00\x00\x00\x0dcore/src/a.rs\x00\x00\x00\x00\x00\x00\x00\x03one" +
		"\x00\x00\x00\x00\x00\x00\x00\x0aios/core.h\x00\x00\x00\x00\x00\x00\x00\x05three"))
	text, err := json.Marshal(receipt{SourceHash: hex.EncodeToString(want[:])})
	if err != nil {
		t.Fatal(err)
	}
	framework := filepath.Join(root, "ios", "Core.xcframework")
	if err := os.MkdirAll(framework, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(framework, "SOURCE_HASH.json"), text, 0o644); err != nil {
		t.Fatal(err)
	}
	if err := c.check(); err != nil {
		t.Fatal(err)
	}
	extra := filepath.Join(root, "core", "extra")
	if err := os.WriteFile(extra, nil, 0o644); err != nil {
		t.Fatal(err)
	}
	if err := c.check(); err == nil || !strings.Contains(err.Error(), "older sources") {
		t.Errorf("a new optional source gave %v", err)
	}
}

func TestRefusesSettings(t *testing.T) {
	for name, change := range map[string][2]string{
		"a source outside":   {`"core/src"`, `"../src"`},
		"another platform":   {`"aarch64-apple-ios"`, `"aarch64-apple-darwin"`},
		"a receipt outside":  {`"SOURCE_HASH.json"`, `"../SOURCE_HASH.json"`},
		"an unknown setting": {`"root"`, `"rooot"`},
		"not a framework":    {`Core.xcframework`, `Core`},
	} {
		if _, _, err := app(t, strings.Replace(settings, change[0], change[1], 1)); err == nil {
			t.Errorf("%s was accepted", name)
		}
	}
}

func TestBuildsOnlyThroughGate(t *testing.T) {
	_, c, err := app(t, settings)
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv("CARGO_TARGET_DIR", "")
	if err := c.build(); err == nil || !strings.Contains(err.Error(), "Gate") {
		t.Errorf("a build outside Gate gave %v", err)
	}
}

//go:build windows || linux || darwin

package installed

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/e2e"
)

func put(t *testing.T, path, content string) string {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
	return path
}

func digest(content string) string { return e2e.SHA256Hex([]byte(content)) }

type fixtureDelivery struct {
	root    string
	options DeliveryOptions
	receipt Receipt
}

func newDelivery(t *testing.T) *fixtureDelivery {
	t.Helper()
	root := t.TempDir()
	repo := filepath.Join(root, "checkout")
	put(t, filepath.Join(repo, "README"), "x")
	macos := filepath.Join(root, "App.app", "Contents", "MacOS")
	resources := filepath.Join(root, "App.app", "Contents", "Resources")
	put(t, filepath.Join(resources, "runtime", "tool"), "tool")
	revision := strings.Repeat("a1", 20)
	return &fixtureDelivery{
		root: root,
		options: DeliveryOptions{
			ReceiptPath:   filepath.Join(root, "delivery.json"),
			Repo:          repo,
			GOOS:          "darwin",
			ResourceDirOf: func(string) string { return resources },
		},
		receipt: Receipt{
			EnginePath:               put(t, filepath.Join(macos, "engine"), "engine"),
			AppPath:                  put(t, filepath.Join(macos, "app"), "app"),
			SourceRevision:           revision,
			SourceBinding:            "exact",
			ObservedCheckoutRevision: revision,
			EngineSHA256:             digest("engine"),
			AppSHA256:                digest("app"),
			Resources:                map[string]Resource{"runtime/tool": {Bytes: 4, SHA256: digest("tool")}},
		},
	}
}

func (f *fixtureDelivery) verify(t *testing.T) error {
	t.Helper()
	raw, err := json.Marshal(f.receipt)
	if err != nil {
		t.Fatal(err)
	}
	put(t, f.options.ReceiptPath, string(raw))
	_, err = VerifyDelivery(f.options)
	return err
}

func TestDeliveryAccepted(t *testing.T) {
	if err := newDelivery(t).verify(t); err != nil {
		t.Fatal(err)
	}
}

func TestDeliveryRefusals(t *testing.T) {
	cases := []struct {
		want   string
		damage func(*testing.T, *fixtureDelivery)
	}{
		{"exact source_revision", func(_ *testing.T, f *fixtureDelivery) {
			f.receipt.SourceRevision, f.receipt.ObservedCheckoutRevision = "abc", "abc"
		}},
		{"source_binding", func(_ *testing.T, f *fixtureDelivery) { f.receipt.SourceBinding = "near" }},
		{"checkout revision differs", func(_ *testing.T, f *fixtureDelivery) {
			f.receipt.ObservedCheckoutRevision = strings.Repeat("b", 40)
		}},
		{"engine override", func(t *testing.T, f *fixtureDelivery) {
			f.options.EngineOverride = put(t, filepath.Join(f.root, "other"), "engine")
		}},
		{"outside checkout", func(_ *testing.T, f *fixtureDelivery) { f.options.Repo = f.root }},
		{"siblings", func(t *testing.T, f *fixtureDelivery) {
			f.receipt.AppPath = put(t, filepath.Join(f.root, "B.app", "Contents", "MacOS", "app"), "app")
		}},
		{"Mac bundle", func(t *testing.T, f *fixtureDelivery) {
			f.receipt.EnginePath = put(t, filepath.Join(f.root, "bin", "engine"), "engine")
			f.receipt.AppPath = put(t, filepath.Join(f.root, "bin", "app"), "app")
		}},
		{"engine hash", func(_ *testing.T, f *fixtureDelivery) { f.receipt.EngineSHA256 = digest("x") }},
		{"app hash", func(_ *testing.T, f *fixtureDelivery) { f.receipt.AppSHA256 = digest("x") }},
		{"size changed", func(_ *testing.T, f *fixtureDelivery) {
			f.receipt.Resources["runtime/tool"] = Resource{Bytes: 5, SHA256: digest("tool")}
		}},
		{"hash changed", func(_ *testing.T, f *fixtureDelivery) {
			f.receipt.Resources["runtime/tool"] = Resource{Bytes: 4, SHA256: digest("x")}
		}},
		{"resource missing", func(_ *testing.T, f *fixtureDelivery) {
			f.receipt.Resources["runtime/absent"] = Resource{Bytes: 1, SHA256: digest("x")}
		}},
		{"leaves the resource folder", func(_ *testing.T, f *fixtureDelivery) {
			f.receipt.Resources["../MacOS/app"] = Resource{Bytes: 3, SHA256: digest("app")}
		}},
		{"gives it a size or hash", func(_ *testing.T, f *fixtureDelivery) {
			f.receipt.Resources["runtime"] = Resource{Bytes: 4, SHA256: digest("tool")}
		}},
		{"no resource file", func(_ *testing.T, f *fixtureDelivery) { f.receipt.Resources = nil }},
	}
	for _, c := range cases {
		t.Run(c.want, func(t *testing.T) {
			f := newDelivery(t)
			c.damage(t, f)
			if err := f.verify(t); err == nil || !strings.Contains(err.Error(), c.want) {
				t.Fatalf("want %q, got %v", c.want, err)
			}
		})
	}
}

func TestFindDeliveryReceipts(t *testing.T) {
	root := t.TempDir()
	put(t, filepath.Join(root, "old", "delivery.json"), `{"engine_sha256":"e","app_sha256":"a","verified_at":"2026-01"}`)
	put(t, filepath.Join(root, "new", "delivery.json"), `{"engine_sha256":"e","app_sha256":"a","verified_at":"2026-02"}`)
	put(t, filepath.Join(root, "wrong", "delivery.json"), `{"engine_sha256":"e","app_sha256":"z"}`)
	put(t, filepath.Join(root, "bad", "delivery.json"), `{`)
	found, err := FindDeliveryReceipts(root, "e", "a", 0)
	if err != nil || len(found) != 2 || found[0].VerifiedAt != "2026-02" {
		t.Fatalf("%v %v", found, err)
	}
	if _, err := FindDeliveryReceipts(root, "", "a", 0); err == nil {
		t.Fatal("an empty hash was accepted")
	}
}

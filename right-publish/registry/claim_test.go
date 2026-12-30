package registry

import (
	"errors"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/pelletier/go-toml/v2"
)

func claimFiles() map[string]string {
	files := maps.Clone(crateFiles)
	files["crates/rightkit-aa/Cargo.toml"] = "[package]\nname = \"rightkit-aa\"\nversion = \"0.1.0\"\nedition.workspace = true\ndescription = \"Half of it.\"\n[dependencies]\nrightkit-bb = { path = \"../rightkit-bb\", version = \"0.1\" }\n"
	files["crates/rightkit-aa/src/lib.rs"] = "pub fn half( {"
	files["crates/rightkit-bb/Cargo.toml"] = "[package]\nname = \"rightkit-bb\"\n"
	files["crates/rightkit-bb/src/main.rs"] = "fn main() {}"
	return files
}

// Code that does not compile, a dependency that is not live, no Gate pass, a branch that is not merged: a new name goes out.
func TestANewNameGoesOutInAnyState(t *testing.T) {
	b := newBench(t, claimFiles())
	b.git("checkout", "-q", "-b", "side")
	b.git("commit", "-q", "--allow-empty", "-m", "two")
	b.git("push", "-q", "origin", "side")
	b.Commit = b.git("rev-parse", "HEAD")
	b.stored = func(string) storedPass { t.Fatal("Gate was asked"); return storedPass{} }
	if err := b.Claim([]string{"rightkit-aa", "rightkit-bb"}); err != nil {
		t.Fatal(err)
	}
	if got := b.published(); !slices.Equal(got, []string{"rightkit-aa", "rightkit-bb"}) {
		t.Fatalf("published %q", got)
	}
}

func TestATakenNameIsLeftAloneAndAFailureHoldsUpNoOther(t *testing.T) {
	b := newBench(t, claimFiles())
	b.live["rightkit-aa"] = "x"
	if err := b.Claim([]string{"rightkit-aa", "rightkit-bb"}); err != nil {
		t.Fatal(err)
	}
	if got := b.published(); !slices.Equal(got, []string{"rightkit-bb"}) {
		t.Fatalf("published %q", got)
	}
	b = newBench(t, claimFiles())
	b.upload = func(crate string) error {
		if crate == "rightkit-aa" {
			return errors.New("no")
		}
		return nil
	}
	refused(t, b.Claim([]string{"rightkit-aa", "rightkit-bb"}), "publishing rightkit-aa 0.0.1")
	if b.live["rightkit-bb"] == "" {
		t.Fatal("the second name did not go out")
	}
}

func TestAClaimIsRefused(t *testing.T) {
	for want, change := range map[string]func(*bench, map[string]string){
		"is on no branch of origin": func(b *bench, _ map[string]string) {
			b.git("checkout", "-q", "--detach") // the bench is its own origin, so a branch would be there at once
			b.git("commit", "-q", "--allow-empty", "-m", "two")
			b.Commit = b.git("rev-parse", "HEAD")
		},
		"looks like a secret": nil, "publish = false": nil, "no code yet": nil,
	} {
		t.Run(want, func(t *testing.T) {
			files := claimFiles()
			switch want {
			case "looks like a secret":
				files["crates/rightkit-aa/src/key.pem"] = "-----BEGIN " + "PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQ\n-----END " + "PRIVATE KEY-----\n"
			case "publish = false":
				files["crates/rightkit-aa/Cargo.toml"] = "[package]\nname = \"rightkit-aa\"\npublish = false\n"
			case "no code yet":
				delete(files, "crates/rightkit-aa/src/lib.rs")
			}
			b := newBench(t, files)
			if change != nil {
				change(b, files)
			}
			refused(t, b.Claim([]string{"rightkit-aa"}), want)
			if got := b.published(); got != nil {
				t.Fatalf("published %q", got)
			}
		})
	}
}

func TestAClaimStandsAlone(t *testing.T) {
	dir := t.TempDir()
	if err := os.MkdirAll(filepath.Join(dir, "src"), 0o755); err != nil {
		t.Fatal(err)
	}
	files := claimFiles()
	for name, text := range map[string]string{"Cargo.toml": files["crates/rightkit-aa/Cargo.toml"], "src/lib.rs": "", "README.md": "# Own words\n"} {
		if err := os.WriteFile(filepath.Join(dir, name), []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	if err := claimManifest(dir, "rightkit-aa"); err != nil {
		t.Fatal(err)
	}
	text, _ := os.ReadFile(filepath.Join(dir, "Cargo.toml"))
	var got struct {
		Package      map[string]any
		Dependencies map[string]any
	}
	if err := toml.Unmarshal(text, &got); err != nil {
		t.Fatal(err)
	}
	if got.Dependencies != nil || !strings.Contains(string(text), "[workspace]") || got.Package["version"] != ClaimVersion || got.Package["description"] != "Half of it." || got.Package["edition"] != "2021" {
		t.Fatalf("got %s", text)
	}
	readme, _ := os.ReadFile(filepath.Join(dir, "README.md"))
	if !strings.HasPrefix(string(readme), "> Early, in development.") || !strings.Contains(string(readme), "Own words") {
		t.Fatalf("got %s", readme)
	}
}

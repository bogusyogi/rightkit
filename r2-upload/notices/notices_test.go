package notices

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

const lock = `version = 4

[[package]]
name = "app"
version = "1.0.0"
dependencies = [
 "zeta",
]

[[package]]
name = "zeta"
version = "2.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "bb"

[[package]]
name = "alpha"
version = "0.1.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "aa"
`

func put(t *testing.T, root string, files map[string]string) {
	t.Helper()
	for name, text := range files {
		path := filepath.Join(root, filepath.FromSlash(name))
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
	}
}

func app(t *testing.T, settings string) string {
	t.Helper()
	root := t.TempDir()
	put(t, root, map[string]string{
		".git/HEAD": "", "app/right-notices.json": settings, "app/page.hbs": "x", "app/Cargo.toml": "", "app/Cargo.lock": lock,
		"engine/Cargo.toml": "", "engine/Cargo.lock": strings.ReplaceAll(lock, `"aa"`, `"cc"`),
	})
	return filepath.Join(root, "app", "right-notices.json")
}

func TestTheDigestIsOfTheCratesFromOutside(t *testing.T) {
	// The value the old Node tool gave for the same lock, so a page it made still compares.
	const known = "39e0cc59ccc2658c78aa2cedad88ba51bc12fdceb6840b350e3ab37a9a8f8718"
	for _, text := range []string{lock, strings.ReplaceAll(lock, "\n", "\r\n"), strings.Replace(lock, "1.0.0", "1.0.1", 1)} {
		if got := crates(text); got != known {
			t.Errorf("got %s", got)
		}
	}
	if crates(strings.Replace(lock, `"aa"`, `"cc"`, 1)) == known {
		t.Error("another crate gives the same digest")
	}
}

func TestTwoManifestsBecomeOnePageThatNamesBothLocks(t *testing.T) {
	s, err := Read(app(t, `{"product":"A & B","output":"out.html","template":"page.hbs","manifests":[
		{"label":"Shell","path":"Cargo.toml"},{"label":"Engine","path":"../engine/Cargo.toml"}],"features":["one","two"]}`))
	if err != nil {
		t.Fatal(err)
	}
	var asked []string
	page, err := s.make(func(folder string, args []string) (string, error) {
		asked = append(asked, strings.Join(args, " "))
		return "<html><body class=\"x\">\r\n<p>" + filepath.Base(filepath.Dir(args[4])) + "</p>\r\n</body></html>\r\n\r\n", nil
	})
	if err != nil {
		t.Fatal(err)
	}
	if len(asked) != 2 || !strings.HasPrefix(asked[0], "generate --frozen --fail --manifest-path ") || !strings.Contains(asked[0], " --features one,two ") {
		t.Errorf("asked %q", asked)
	}
	for _, want := range []string{"<h2>Shell</h2>\n<p>app</p>", "<h2>Engine</h2>\n<p>engine</p>", "Build provenance: A &amp; B; inputs: app/Cargo.lock deps-sha256=", ", engine/Cargo.lock deps-sha256="} {
		if !strings.Contains(page, want) {
			t.Errorf("no %q in\n%s", want, page)
		}
	}
	if strings.Count(page, "<body") != 1 || strings.Count(page, "</body>") != 1 || strings.Contains(page, "\r") || !strings.HasSuffix(page, "</body></html>\n") {
		t.Errorf("not one tidy page:\n%s", page)
	}
}

func TestAnEmptyPageIsRefused(t *testing.T) {
	s, err := Read(app(t, `{"product":"A","output":"out.html","template":"page.hbs","manifests":[{"path":"Cargo.toml"}]}`))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := s.make(func(string, []string) (string, error) { return " \n", nil }); err == nil {
		t.Error("an empty page passed")
	}
}

func TestSettingsThatWouldMislead(t *testing.T) {
	for name, settings := range map[string]string{
		"unknown":        `{"product":"A","output":"o","template":"page.hbs","manifests":[{"path":"Cargo.toml"}],"outptu":"x"}`,
		"no manifest":    `{"product":"A","output":"o","template":"page.hbs"}`,
		"no product":     `{"output":"o","template":"page.hbs","manifests":[{"path":"Cargo.toml"}]}`,
		"outside":        `{"product":"A","output":"../../o","template":"page.hbs","manifests":[{"path":"Cargo.toml"}]}`,
		"template gone":  `{"product":"A","output":"o","template":"no.hbs","manifests":[{"path":"Cargo.toml"}]}`,
		"no label":       `{"product":"A","output":"o","template":"page.hbs","manifests":[{"path":"Cargo.toml"},{"path":"../engine/Cargo.toml"}]}`,
		"both features":  `{"product":"A","output":"o","template":"page.hbs","manifests":[{"path":"Cargo.toml"}],"features":["a"],"allFeatures":true}`,
		"feature a flag": `{"product":"A","output":"o","template":"page.hbs","manifests":[{"path":"Cargo.toml"}],"features":["--x y"]}`,
	} {
		if _, err := Read(app(t, settings)); err == nil {
			t.Errorf("%s: accepted", name)
		}
	}
}

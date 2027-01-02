// Package catalog_test drives the built rightkit-catalog on catalog folders made for each case.
package catalog_test

import (
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/programs"
)

func TestMain(m *testing.M) { os.Exit(programs.Main(m)) }

func run(t *testing.T, args ...string) programs.Out {
	t.Helper()
	return programs.Run(t, exec.Command(programs.Path(t, "rightkit-catalog"), args...))
}

// folder holds the named files.
func folder(t *testing.T, files map[string]string) string {
	t.Helper()
	dir := t.TempDir()
	for name, text := range files {
		if err := os.WriteFile(filepath.Join(dir, name), []byte(text), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	return dir
}

// table is the file the program writes for target. A second run must give the same bytes.
func table(t *testing.T, dir, target string) string {
	t.Helper()
	var texts [2]string
	for i := range texts {
		out := filepath.Join(t.TempDir(), "made", "table")
		if got := run(t, "generate", dir, "--target", target, "--out", out); got.Code != 0 {
			t.Fatalf("generate %s: exit %d, %s", target, got.Code, got.Stderr)
		}
		text, err := os.ReadFile(out)
		if err != nil {
			t.Fatal(err)
		}
		texts[i] = string(text)
	}
	if texts[0] != texts[1] {
		t.Errorf("%s: two runs on one catalog differ", target)
	}
	return texts[0]
}

func holds(t *testing.T, what, text string, parts ...string) {
	t.Helper()
	for _, part := range parts {
		if !strings.Contains(text, part) {
			t.Errorf("%s lacks %q:\n%s", what, part, text)
		}
	}
}

// findings are the lines below "N problem(s):", sorted.
func findings(t *testing.T, dir string) []string {
	t.Helper()
	got := run(t, "check", dir)
	if got.Code != 1 {
		t.Fatalf("check: exit %d, want 1: %s", got.Code, got.Stderr)
	}
	_, list, found := strings.Cut(strings.ReplaceAll(got.Stderr, "\r\n", "\n"), " problem(s):\n")
	if !found {
		t.Fatalf("check named no findings: %s", got.Stderr)
	}
	lines := strings.Split(strings.TrimSpace(list), "\n")
	slices.Sort(lines)
	return lines
}

func complete(t *testing.T, dir string) {
	t.Helper()
	if got := run(t, "check", dir); got.Code != 0 || got.Stderr != "" {
		t.Errorf("check: exit %d, %s", got.Code, got.Stderr)
	}
}

func TestEveryNameOfATargetIsKnownAndNoOther(t *testing.T) {
	dir := folder(t, map[string]string{"en.json": `{"ok": "OK"}`})
	same := func(names ...string) string {
		first := table(t, dir, names[0])
		for _, name := range names[1:] {
			if table(t, dir, name) != first {
				t.Errorf("%s and %s give different tables", names[0], name)
			}
		}
		return first
	}
	ts, rust, swift := same("ts", "typescript"), same("rust", "rs"), same("swift")
	if ts == rust || rust == swift || ts == swift {
		t.Error("two targets give the same table")
	}
	for _, name := range []string{"python", ""} {
		out := filepath.Join(t.TempDir(), "table")
		if got := run(t, "generate", dir, "--target", name, "--out", out); got.Code != 2 {
			t.Errorf("--target %q: exit %d, want 2", name, got.Code)
		}
		if _, err := os.Stat(out); err == nil {
			t.Errorf("--target %q wrote a table", name)
		}
	}
}

func TestNestedObjectsBecomeDottedKeysAndOtherShapesAreRefused(t *testing.T) {
	text := table(t, folder(t, map[string]string{
		"en.json": `{"menu": {"file": {"open": "Open", "save": "Save"}}, "title": "App"}`,
	}), "ts")
	holds(t, "the table", text, `"menu.file.open": "Open",`, `"menu.file.save": "Save",`, `"title": "App",`)
	if n := strings.Count(text, "    \""); n != 3 {
		t.Errorf("%d keys, want 3:\n%s", n, text)
	}
	for _, bad := range []string{
		`"just a string"`, `["a", "b"]`,
		`{"count": 42}`, `{"flag": true}`, `{"empty": null}`, `{"list": ["a"]}`,
		`{"": "oops"}`, `{"menu.open": "Open"}`,
		`{"menu": `,
	} {
		got := run(t, "check", folder(t, map[string]string{"en.json": bad}))
		if got.Code != 1 || !strings.Contains(got.Stderr, "en.json") {
			t.Errorf("%s: exit %d, %q; want 1 and the file's name", bad, got.Code, got.Stderr)
		}
	}
}

func TestPlaceholdersAreComparedByNameOnly(t *testing.T) {
	// Each English message and a German one that uses the same placeholders in its own way.
	complete(t, folder(t, map[string]string{
		"en.json": `{"a": "Moved {count} files from {src} to {dst} ({count} total)", "b": "Literal {{not_a_placeholder}} and {real}", "c": "Formatted { count , number }", "d": "No placeholders {{escaped}} or {} or {   }"}`,
		"de.json": `{"a": "{dst} {src} {count}", "b": "{real}", "c": "{count}", "d": "Keine"}`,
	}))
	got := findings(t, folder(t, map[string]string{
		"en.json": `{"a": "Moved {count} files from {src} to {dst} ({count} total)", "b": "Literal {{not_a_placeholder}} and {real}", "c": "Formatted { count , number }", "d": "No placeholders {{escaped}} or {} or {   }"}`,
		"de.json": `{"a": "ohne", "b": "ohne", "c": "ohne", "d": "{neu}"}`,
	}))
	want := []string{
		`de: a uses [], en uses ["count", "dst", "src"]`,
		`de: b uses [], en uses ["real"]`,
		`de: c uses [], en uses ["count"]`,
		`de: d uses ["neu"], en uses []`,
	}
	if !slices.Equal(got, want) {
		t.Errorf("got  %q\nwant %q", got, want)
	}
}

func TestEveryKindOfIncompleteLocaleIsNamed(t *testing.T) {
	english := `{"greeting": "Hello {name}", "ok": "OK", "empty_check": "Present"}`
	got := findings(t, folder(t, map[string]string{
		"en.json": english,
		"de.json": `{"greeting": "Hallo {user}", "empty_check": "   ", "stale": "Veraltet"}`,
	}))
	want := []string{
		`de: greeting uses ["user"], en uses ["name"]`,
		"de: missing empty_check",
		"de: missing ok",
		"de: stale is not in en",
	}
	if !slices.Equal(got, want) {
		t.Errorf("got  %q\nwant %q", got, want)
	}
	complete(t, folder(t, map[string]string{
		"en.json": english,
		"de.json": `{"greeting": "Hallo {name}", "ok": "OK", "empty_check": "Vorhanden"}`,
	}))
}

func TestTheEnglishFileIsRequiredAndOtherFilesAreNotRead(t *testing.T) {
	files := map[string]string{"de.json": `{"ok": "OK"}`, "README.txt": "ignore me"}
	if got := run(t, "check", folder(t, files)); got.Code != 1 || !strings.Contains(got.Stderr, "en.json is required") {
		t.Errorf("without en.json: exit %d, %s", got.Code, got.Stderr)
	}
	files["en.json"] = `{"ok": "OK"}`
	dir := folder(t, files)
	complete(t, dir)
	holds(t, "the table", table(t, dir, "rust"), `pub static LOCALES: &[&str] = &["de", "en"];`)
}

func TestTheTablesAreEscapedForTheirLanguage(t *testing.T) {
	message := `{"menu": {"open": "Open \"File\"\nPath\\1\t\u0007"}, "ok": "OK"}`
	dir := folder(t, map[string]string{"en.json": message, "zh-hant.json": message})
	holds(t, "TypeScript", table(t, dir, "ts"),
		"export const messages = {",
		"export type Locale = keyof typeof messages;",
		`export type MessageKey = keyof (typeof messages)["en"];`,
		`"menu.open": "Open \"File\"\nPath\\1\t\u0007",`)
	holds(t, "Rust", table(t, dir, "rust"),
		"pub static MESSAGES_EN: Table = &[",
		"pub static MESSAGES_ZH_HANT: Table = &[",
		`pub static LOCALES: &[&str] = &["en", "zh-hant"];`,
		`"zh-hant" => Some(MESSAGES_ZH_HANT),`)
	holds(t, "Swift", table(t, dir, "swift"),
		"public enum Catalog {",
		`"Open \"File\"\nPath\\1\t\u{7}"`,
		`"zh-hant": messages_ZH_HANT,`)
	// A Swift dictionary with no entry is written [:].
	empty := folder(t, map[string]string{"en.json": "{}", "zh-hant.json": "{}"})
	holds(t, "an empty Swift table", table(t, empty, "swift"),
		"private static let messages_ZH_HANT: [String: String] = [\n        :\n    ]")
}

func TestCheckTellsAStaleTableAndWritesNothing(t *testing.T) {
	dir := folder(t, map[string]string{"en.json": `{"ok": "OK"}`})
	out := filepath.Join(t.TempDir(), "table.ts")
	check := func() int { return run(t, "generate", dir, "--target", "ts", "--out", out, "--check").Code }
	if code := check(); code != 1 {
		t.Errorf("no table: exit %d, want 1", code)
	}
	if _, err := os.Stat(out); err == nil {
		t.Error("--check wrote the table")
	}
	if got := run(t, "generate", dir, "--target", "ts", "--out", out); got.Code != 0 {
		t.Fatal(got.Stderr)
	}
	if code := check(); code != 0 {
		t.Errorf("a fresh table: exit %d, want 0", code)
	}
	if err := os.WriteFile(out, []byte("// edited\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	if code := check(); code != 1 {
		t.Errorf("an edited table: exit %d, want 1", code)
	}
}

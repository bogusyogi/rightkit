// Package journeys runs the Go journeys an app lists in journeys.toml and writes down what each one did. It compiles nothing: a journey
// is one test of a test program the gate built and stored. A journey counts as passed only when its test says so; an unknown, missing or
// skipped journey never does. The result informs the owner. No release reads it.
package journeys

import (
	"fmt"
	"go/ast"
	"go/parser"
	"go/token"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"runtime"
	"slices"
	"strings"

	"github.com/bogusyogi/rightkit/qa/go/gateoutput"
	"github.com/bogusyogi/rightkit/qa/go/internal/manifesttoml"
)

// Journey is one leaf, a group of leaves or an explicit declaration.
type Journey struct {
	ID                   string
	Title                string
	Platforms            []string
	Surface, Tier, Class string
	Tokens, Members      []string
	Batch, Reset         string
	ReleaseCritical      bool // Descriptive only. This value never controls release admission.
	// Declared is state = "declared": the feature is not built, so there is nothing to run.
	Declared bool
	// Go is nil when the entry names no Go test.
	Go *GoTest
}

// GoTest is go = { output = "<gate workspace>/<program>", dir = "<package folder>", test = "<TestName>" }; test may also be a list. The
// output is named without ".exe"; each test starts in dir, as `go test` would start it.
type GoTest struct {
	Output, Dir string
	Tests       []string
}

// Programs is [programs]: the private dev app and the right-ctl that drives it, each "<gate workspace>/<program>" without ".exe".
type Programs struct{ App, Controller string }

// Manifest is a checked journeys.toml.
type Manifest struct {
	App string
	// Programs names the Gate outputs a desktop session must run. It is empty in an app that has none.
	Programs Programs
	Journeys []Journey
}

var (
	idForm   = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9-]*$`)
	testForm = regexp.MustCompile(`^Test(?:[A-Z0-9_][A-Za-z0-9_]*)?$`)
)

// ReadManifest reads the text of root's journeys.toml. It refuses a bad entry, a repeated id and a Go test that is not in its folder.
func ReadManifest(root, text string) (*Manifest, error) {
	doc, err := manifesttoml.Parse(text)
	if err != nil {
		return nil, err
	}
	if doc["version"] != int64(1) {
		return nil, fmt.Errorf("version must be 1, found %v", doc["version"])
	}
	for key := range doc {
		switch key {
		case "app", "version", "journey", "tests", "programs":
		default:
			return nil, fmt.Errorf("unsupported manifest key %q", key)
		}
	}
	if baseline, exists := doc["tests"]; exists {
		settings, ok := baseline.(map[string]any)
		n, number := settings["untagged_baseline"].(int64)
		if !ok || len(settings) != 1 || !number || n < 0 {
			return nil, fmt.Errorf("tests must contain only a non-negative untagged_baseline")
		}
	}
	m := &Manifest{}
	if m.App, _ = doc["app"].(string); !idForm.MatchString(m.App) {
		return nil, fmt.Errorf("app is missing")
	}
	if programs, exists := doc["programs"]; exists {
		if m.Programs, err = readPrograms(programs); err != nil {
			return nil, err
		}
	}
	entries, _ := doc["journey"].([]any)
	if len(entries) == 0 {
		return nil, fmt.Errorf("no [[journey]] is listed")
	}
	seen := map[string]bool{}
	for i, e := range entries {
		table, _ := e.(map[string]any)
		j, err := readJourney(root, table)
		if err != nil {
			return nil, fmt.Errorf("journey %d (%v): %w", i+1, table["id"], err)
		}
		if key := strings.ToLower(j.ID); seen[key] {
			return nil, fmt.Errorf("journey %s is listed twice", j.ID)
		} else {
			seen[key] = true
		}
		m.Journeys = append(m.Journeys, j)
	}
	if err := m.validateMappings(); err != nil {
		return nil, err
	}
	return m, nil
}

func readPrograms(spec any) (Programs, error) {
	table, _ := spec.(map[string]any)
	app, _ := table["app"].(string)
	controller, _ := table["controller"].(string)
	if len(table) != 2 || app == "" || controller == "" {
		return Programs{}, fmt.Errorf("programs must contain exactly app and controller")
	}
	for _, ref := range []string{app, controller} {
		if _, err := gateoutput.ParseRef(ref); err != nil {
			return Programs{}, err
		}
	}
	return Programs{App: app, Controller: controller}, nil
}

func readJourney(root string, table map[string]any) (Journey, error) {
	var j Journey
	if j.ID, _ = table["id"].(string); !idForm.MatchString(j.ID) {
		return j, fmt.Errorf("the id must be letters, digits and '-'")
	}
	if j.Title, _ = table["title"].(string); j.Title == "" {
		return j, fmt.Errorf("title is missing")
	}
	platforms, _ := table["platforms"].([]any)
	for _, p := range platforms {
		name, _ := p.(string)
		if !slices.Contains([]string{"macos", "windows", "linux", "ios", "android"}, name) {
			return j, fmt.Errorf("unknown platform %v", p)
		}
		if slices.Contains(j.Platforms, name) {
			return j, fmt.Errorf("platform %s is listed twice", name)
		}
		j.Platforms = append(j.Platforms, name)
	}
	if len(j.Platforms) == 0 {
		return j, fmt.Errorf("platforms is missing")
	}
	switch table["state"] {
	case nil, "runnable":
	case "declared":
		j.Declared = true
	default:
		return j, fmt.Errorf("state must be runnable or declared, found %v", table["state"])
	}
	if err := j.readPolicy(table); err != nil {
		return j, err
	}
	spec, has := table["go"]
	if !has {
		if !j.Declared && len(j.Members) == 0 && j.Surface != "" {
			return j, fmt.Errorf("no Go test for %s", j.ID)
		}
		return j, nil
	}
	if len(j.Members) > 0 {
		return j, fmt.Errorf("a group cannot also run a Go test")
	}
	if j.Declared {
		return j, fmt.Errorf("a declared journey has nothing to run, but names a Go test")
	}
	g, err := readGoTest(root, spec)
	j.Go = g
	return j, err
}

func readGoTest(root string, spec any) (*GoTest, error) {
	table, _ := spec.(map[string]any)
	g := &GoTest{}
	fields := map[string]*string{"output": &g.Output, "dir": &g.Dir}
	for key, value := range table {
		if key == "test" {
			names, isList := value.([]any)
			if !isList {
				names = []any{value}
			}
			for _, n := range names {
				name, _ := n.(string)
				if !testForm.MatchString(name) {
					return nil, fmt.Errorf("go: test %v is not the name of a test", n)
				}
				if slices.Contains(g.Tests, name) {
					return nil, fmt.Errorf("go: test %s is named twice", name)
				}
				g.Tests = append(g.Tests, name)
			}
			continue
		}
		field, known := fields[key]
		text, isText := value.(string)
		if !known || !isText {
			return nil, fmt.Errorf("go: %q is unknown or not a text", key)
		}
		*field = text
	}
	if _, err := gateoutput.ParseRef(g.Output); err != nil {
		return nil, err
	}
	if len(g.Tests) == 0 {
		return nil, fmt.Errorf("go: test is missing")
	}
	if !filepath.IsLocal(filepath.FromSlash(g.Dir)) || strings.ContainsAny(g.Dir, "\\:") || path.Clean(g.Dir) != g.Dir {
		return nil, fmt.Errorf("go: dir %q is not inside the app", g.Dir)
	}
	dir, err := testFolder(root, g.Dir)
	if err != nil {
		return nil, err
	}
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil, err
	}
	found := make(map[string]bool)
	for _, entry := range entries {
		if entry.IsDir() || !strings.HasSuffix(entry.Name(), "_test.go") {
			continue
		}
		if entry.Type()&os.ModeSymlink != 0 {
			return nil, fmt.Errorf("go: test source must be a regular file")
		}
		file, err := parser.ParseFile(token.NewFileSet(), filepath.Join(dir, entry.Name()), nil, parser.SkipObjectResolution)
		if err != nil {
			return nil, err
		}
		for _, decl := range file.Decls {
			f, ok := decl.(*ast.FuncDecl)
			if !ok || f.Recv != nil || f.Type.TypeParams != nil || f.Type.Results != nil || f.Type.Params.NumFields() != 1 || f.Body == nil {
				continue
			}
			arg, ok := f.Type.Params.List[0].Type.(*ast.StarExpr)
			if !ok {
				continue
			}
			typ, ok := arg.X.(*ast.SelectorExpr)
			if !ok || typ.Sel.Name != "T" {
				continue
			}
			pkg, ok := typ.X.(*ast.Ident)
			if ok && pkg.Name == "testing" {
				found[f.Name.Name] = true
			}
		}
	}
	for _, test := range g.Tests {
		if !found[test] {
			return nil, fmt.Errorf("go: no %s in %s", test, g.Dir)
		}
	}
	return g, nil
}

// Platform is this computer's name in journeys.toml.
func Platform() string {
	if runtime.GOOS == "darwin" {
		return "macos"
	}
	return runtime.GOOS
}

// testFolder rejects a redirected package before the process can inherit it as its working directory.
func testFolder(root, dir string) (string, error) {
	base, err := filepath.Abs(root)
	if err != nil {
		return "", err
	}
	base, err = filepath.EvalSymlinks(base)
	if err != nil {
		return "", err
	}
	want := filepath.Join(base, filepath.FromSlash(dir))
	got, err := filepath.EvalSymlinks(want)
	if err != nil {
		return "", err
	}
	if want != got {
		return "", fmt.Errorf("go: dir %q redirects outside its selected package", dir)
	}
	return got, nil
}

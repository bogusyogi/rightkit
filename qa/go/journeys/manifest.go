// Package journeys runs the Go journeys an app lists in journeys.toml and writes down what each one did. It compiles nothing: a journey
// is one test of a test program the gate built and stored. A journey counts as passed only when its test says so; an unknown, missing or
// skipped journey never does. The result informs the owner. No release reads it.
package journeys

import (
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"runtime"
	"slices"
	"strings"

	"github.com/bogusyogi/rightkit/qa/go/gateoutput"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// Journey is one [[journey]] of journeys.toml. Keys this package does not use are left alone.
type Journey struct {
	ID        string
	Title     string
	Platforms []string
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

// Manifest is a checked journeys.toml.
type Manifest struct {
	App      string
	Journeys []Journey
}

var (
	idForm   = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9-]*$`)
	testForm = regexp.MustCompile(`^Test[A-Za-z0-9_]*$`)
)

// ReadManifest reads the text of root's journeys.toml. It refuses a bad entry, a repeated id and a Go test that is not in its folder.
func ReadManifest(root, text string) (*Manifest, error) {
	doc, err := owner.ParseTOML(text)
	if err != nil {
		return nil, err
	}
	if doc["version"] != int64(1) {
		return nil, fmt.Errorf("version must be 1, found %v", doc["version"])
	}
	m := &Manifest{}
	if m.App, _ = doc["app"].(string); m.App == "" {
		return nil, fmt.Errorf("app is missing")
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
	return m, nil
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
	spec, has := table["go"]
	if !has {
		return j, nil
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
	if !filepath.IsLocal(filepath.FromSlash(g.Dir)) {
		return nil, fmt.Errorf("go: dir %q is not inside the app", g.Dir)
	}
	files, err := filepath.Glob(filepath.Join(root, filepath.FromSlash(g.Dir), "*_test.go"))
	if err != nil {
		return nil, err
	}
	var source []byte
	for _, file := range files {
		data, err := os.ReadFile(file)
		if err != nil {
			return nil, err
		}
		source = append(append(source, data...), '\n')
	}
	for _, test := range g.Tests {
		if !regexp.MustCompile(`(?m)^func ` + test + `\(\w+ \*testing\.T\)`).Match(source) {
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

// Select picks the journeys of ids, or every journey of the platform that is not only declared. It refuses an id that is unknown,
// repeated, only declared or not for the platform, and an empty choice.
func (m *Manifest) Select(ids []string, platform string) ([]Journey, error) {
	var picked []Journey
	if len(ids) == 0 {
		for _, j := range m.Journeys {
			if !j.Declared && slices.Contains(j.Platforms, platform) {
				picked = append(picked, j)
			}
		}
		if len(picked) == 0 {
			return nil, fmt.Errorf("no journey can run on %s", platform)
		}
		return picked, nil
	}
	for i, id := range ids {
		at := slices.IndexFunc(m.Journeys, func(j Journey) bool { return j.ID == id })
		switch {
		case slices.Contains(ids[:i], id):
			return nil, fmt.Errorf("journey %s is asked for twice", id)
		case at < 0:
			return nil, fmt.Errorf("journey %s is not in journeys.toml", id)
		case m.Journeys[at].Declared:
			return nil, fmt.Errorf("journey %s is only declared: there is nothing to run", id)
		case !slices.Contains(m.Journeys[at].Platforms, platform):
			return nil, fmt.Errorf("journey %s is not for %s", id, platform)
		}
		picked = append(picked, m.Journeys[at])
	}
	return picked, nil
}

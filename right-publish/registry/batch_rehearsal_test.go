package registry

import (
	"encoding/json"
	"fmt"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

type dec30Graph struct {
	Revision string `json:"revision"`
	Count    int    `json:"count"`
	Crates   []struct {
		Name    string     `json:"name"`
		Version string     `json:"version"`
		Normal  []string   `json:"normal"`
		Dev     []string   `json:"dev"`
		Build   []string   `json:"build"`
		Target  [][]string `json:"target"`
	} `json:"crates"`
}

// TestDec30NinetyOneCrateRehearsal exercises the real publication orchestration
// against the 91-crate graph captured from ee942c7116. Cargo, Gate and the two
// registries are deterministic stand-ins. No package is uploaded outside the test server.
func TestDec30NinetyOneCrateRehearsal(t *testing.T) {
	raw, err := os.ReadFile(filepath.Join("testdata", "dec30-crates-graph.json"))
	if err != nil {
		t.Fatal(err)
	}
	var graph dec30Graph
	if err := json.Unmarshal(raw, &graph); err != nil {
		t.Fatal(err)
	}
	if graph.Revision != "ee942c7116" || graph.Count != 91 || len(graph.Crates) != 91 {
		t.Fatalf("bad rehearsal graph: revision=%s count=%d rows=%d", graph.Revision, graph.Count, len(graph.Crates))
	}
	files := maps.Clone(crateFiles)
	names := make([]string, 0, len(graph.Crates))
	byName := make(map[string]struct {
		version            string
		normal, dev, build []string
		target             [][]string
	}, len(graph.Crates))
	for _, c := range graph.Crates {
		names = append(names, c.Name)
		byName[c.Name] = struct {
			version            string
			normal, dev, build []string
			target             [][]string
		}{c.Version, c.Normal, c.Dev, c.Build, c.Target}
		files["crates/"+c.Name+"/Cargo.toml"] = "[package]\nname = \"" + c.Name + "\"\nversion = \"" + c.Version + "\"\n"
	}
	b := newBench(t, files)
	b.versions = map[string]string{}
	for _, item := range graph.Crates {
		b.versions[item.Name] = item.Version
	}
	var gateCalls, packageCalls, uploads, peak int32
	var active int32
	uploaded := make(map[string]bool)
	base := b.Run
	b.Publisher.Run = func(c Command) (string, error) {
		if c.Name == "gate" {
			if slices.Equal(c.Args, []string{"version", "--json"}) {
				return `{"kind":"gate-version","status":"complete","version":"0.6.44"}`, nil
			}
			atomic.AddInt32(&gateCalls, 1)
			workspaces := make(map[string]json.RawMessage, len(names))
			for _, name := range names {
				workspaces[name] = json.RawMessage(`{"status":"pass","build_status":"pass","class_a":"pass","tests_status":"pass","preflight_digest":"` + strings.Repeat("a", 64) + `"}`)
			}
			proof := storedPass{Commit: b.Commit, Tree: b.git("rev-parse", "HEAD^{tree}"), To: "build", ClassA: "pass", Tests: "pass", Build: strings.Repeat("b", 64), Test: strings.Repeat("c", 64), Workspaces: workspaces}
			out, _ := json.Marshal(struct {
				storedPass
				Status      string `json:"status"`
				BuildStatus string `json:"build_status"`
			}{proof, "pass", "pass"})
			return string(out), nil
		}
		if c.Name == "cargo" && len(c.Args) > 0 && c.Args[0] == "metadata" {
			cargoManifest := c.Args[slices.Index(c.Args, "--manifest-path")+1]
			packages := make([]string, 0, len(graph.Crates))
			for _, item := range graph.Crates {
				c := byName[item.Name]
				deps := []string{}
				for _, dep := range c.normal {
					deps = append(deps, fmt.Sprintf(`{"name":%q,"kind":null}`, dep))
				}
				for _, dep := range c.build {
					deps = append(deps, fmt.Sprintf(`{"name":%q,"kind":null}`, dep))
				}
				for _, dep := range c.dev {
					deps = append(deps, fmt.Sprintf(`{"name":%q,"kind":"dev"}`, dep))
				}
				for _, dep := range c.target {
					deps = append(deps, fmt.Sprintf(`{"name":%q,"kind":%q,"target":%q}`, dep[1], strings.TrimSuffix(dep[2], "-dependencies"), dep[0]))
				}
				manifest := filepath.Join(filepath.Dir(cargoManifest), "crates", item.Name, "Cargo.toml")
				packages = append(packages, fmt.Sprintf(`{"name":%q,"version":%q,"manifest_path":%q,"dependencies":[%s]}`, item.Name, c.version, manifest, strings.Join(deps, ",")))
			}
			return `{"packages":[` + strings.Join(packages, ",") + `]}`, nil
		}
		if c.Name == "cargo" && len(c.Args) > 0 && c.Args[0] == "publish" {
			name := filepath.Base(filepath.Dir(c.Args[slices.Index(c.Args, "--manifest-path")+1]))
			b.mu.Lock()
			for _, c := range byName[name].normal {
				if !uploaded[c] {
					t.Errorf("%s uploaded before normal dependency %s", name, c)
				}
			}
			for _, c := range byName[name].build {
				if !uploaded[c] {
					t.Errorf("%s uploaded before build dependency %s", name, c)
				}
			}
			uploads++
			active++
			if active > peak {
				peak = active
			}
			b.mu.Unlock()
			time.Sleep(100 * time.Microsecond)
			b.mu.Lock()
			active--
			uploaded[name] = true
			b.live[name] = sum(name)
			b.mu.Unlock()
			return "", nil
		}
		if c.Name == "cargo" && len(c.Args) > 0 && c.Args[0] == "package" {
			atomic.AddInt32(&packageCalls, 1)
		}
		return base(c)
	}
	start := time.Now()
	if err := b.Crates(names, false); err != nil {
		t.Fatal(err)
	}
	if got := int(atomic.LoadInt32(&uploads)); got != len(names) {
		t.Fatalf("uploaded %d/%d", got, len(names))
	}
	if len(uploaded) != 91 || peak > maxParallelPublishes {
		t.Fatalf("distinct uploads %d, peak %d", len(uploaded), peak)
	}
	if gateCalls != 1 || packageCalls == 0 {
		t.Fatalf("Gate calls=%d package calls=%d", gateCalls, packageCalls)
	}
	t.Logf("91-crate rehearsal: %d uploads, peak=%d, elapsed=%s, package phases=%d", uploads, peak, time.Since(start).Round(time.Millisecond), packageCalls)
}

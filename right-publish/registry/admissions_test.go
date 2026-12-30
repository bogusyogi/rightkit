package registry

import (
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"path/filepath"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

// The aggregate result can be green while one member is missing or stale.
func TestEveryNamedBuildMustPass(t *testing.T) {
	crates := []Crate{{Name: "rightkit-aa"}, {Name: "rightkit-bb"}}
	for _, bad := range []string{"", "status", "class_a", "build_status", "tests_status", "to", "test_digest", "build_digest", "commit", "tree", "row status", "row class_a", "row tests_status", "row build_status", "row preflight_digest", "missing", "extra", "replace", "duplicate"} {
		t.Run("invalid "+bad, func(t *testing.T) {
			key := strings.Repeat("e", 64)
			rows := map[string]map[string]string{}
			for _, c := range crates {
				rows[c.Name] = map[string]string{"status": "pass", "class_a": "pass", "build_status": "pass", "tests_status": "pass", "preflight_digest": key}
			}
			proof := map[string]any{"status": "pass", "class_a": "pass", "build_status": "pass", "tests_status": "pass", "commit": "commit", "tree": "tree", "to": "build", "build_digest": key, "test_digest": key, "workspaces": rows}
			names := slices.Clone(crates)
			switch bad {
			case "":
			case "missing":
				delete(rows, "rightkit-bb")
			case "extra":
				rows["extra"] = rows["rightkit-bb"]
			case "replace":
				rows["extra"] = rows["rightkit-bb"]
				delete(rows, "rightkit-bb")
			case "duplicate":
				names[1] = names[0]
			case "to":
				proof["to"] = "compile"
			default:
				if field, member := strings.CutPrefix(bad, "row "); member {
					rows["rightkit-bb"][field] = "broken"
				} else {
					proof[bad] = "broken"
				}
			}
			raw, err := json.Marshal(proof)
			if err != nil {
				t.Fatal(err)
			}
			if err = admitBatch(raw, "commit", "tree", names); (err == nil) != (bad == "") {
				t.Fatalf("proof %q gave %v", bad, err)
			}
		})
	}
}

// Independent crates may upload concurrently after the single Gate admission.
// This catches a scheduler that still walks every publish in a serial loop.
func TestIndependentCratesPublishConcurrently(t *testing.T) {
	b := newBench(t, crateFiles)
	arrived := make(chan string, 2)
	release := make(chan struct{})
	go func() {
		defer close(release)
		timer := time.NewTimer(10 * time.Second)
		defer timer.Stop()
		var first string
		for range 2 {
			select {
			case dir := <-arrived:
				if dir == "" || dir == first {
					t.Errorf("workers shared target %q", dir)
				}
				first = dir
			case <-timer.C:
				t.Error("independent uploads did not overlap")
				return
			}
		}
	}()
	base := b.Run
	b.Publisher.Run = func(c Command) (string, error) {
		if c.Name == "cargo" && len(c.Args) > 0 && c.Args[0] == "metadata" {
			root := filepath.Dir(c.Args[slices.Index(c.Args, "--manifest-path")+1])
			one := func(name string) string {
				file, _ := json.Marshal(filepath.Join(root, "crates", name, "Cargo.toml"))
				return fmt.Sprintf(`{"name":%q,"version":"0.1.0","manifest_path":%s,"dependencies":[]}`, name, file)
			}
			return `{"packages":[` + one("rightkit-aa") + "," + one("rightkit-bb") + `]}`, nil
		}
		if c.Name == "cargo" && len(c.Args) > 0 && c.Args[0] == "publish" {
			name := filepath.Base(filepath.Dir(c.Args[slices.Index(c.Args, "--manifest-path")+1]))
			arrived <- c.Args[slices.Index(c.Args, "--target-dir")+1]
			<-release
			b.mu.Lock()
			b.live[name] = sum(name)
			b.mu.Unlock()
			return "", nil
		}
		return base(c)
	}
	if err := b.Crates([]string{"rightkit-aa", "rightkit-bb"}, false); err != nil {
		t.Fatal(err)
	}
	<-release
}

func TestFirstPublishFailureStopsUnsubmittedCrates(t *testing.T) {
	files := maps.Clone(crateFiles)
	for _, name := range []string{"rightkit-cc", "rightkit-dd"} {
		files["crates/"+name+"/Cargo.toml"] = "[package]\n"
	}
	b := newBench(t, files)
	var attempts int32
	base := b.Run
	b.Publisher.Run = func(c Command) (string, error) {
		if c.Name == "cargo" && len(c.Args) > 0 && c.Args[0] == "metadata" {
			root := filepath.Dir(c.Args[slices.Index(c.Args, "--manifest-path")+1])
			var packages []string
			for _, name := range []string{"rightkit-aa", "rightkit-bb", "rightkit-cc", "rightkit-dd"} {
				file, _ := json.Marshal(filepath.Join(root, "crates", name, "Cargo.toml"))
				packages = append(packages, fmt.Sprintf(`{"name":%q,"version":"0.1.0","manifest_path":%s,"dependencies":[]}`, name, file))
			}
			return `{"packages":[` + strings.Join(packages, ",") + `]}`, nil
		}
		if c.Name == "cargo" && len(c.Args) > 0 && c.Args[0] == "publish" {
			atomic.AddInt32(&attempts, 1)
			return "", errors.New("publish failed")
		}
		return base(c)
	}
	err := b.Crates([]string{"rightkit-aa", "rightkit-bb", "rightkit-cc", "rightkit-dd"}, false)
	if err == nil || !strings.Contains(err.Error(), "publish failed") {
		t.Fatalf("got %v", err)
	}
	if got := atomic.LoadInt32(&attempts); got < 1 || got > maxParallelPublishes {
		t.Fatalf("failure submitted %d crates, want at most initial worker set", got)
	}
}

func TestBatchFailureCannotBecomeASingleLookup(t *testing.T) {
	b := newBench(t, crateFiles)
	prior := b.Run
	called := 0
	b.Run = func(c Command) (string, error) {
		if c.Name != "gate" {
			return prior(c)
		}
		if slices.Equal(c.Args, []string{"version", "--json"}) {
			return `{"kind":"gate-version","status":"complete","version":"0.6.42"}`, nil
		}
		called++
		want := []string{"stored", b.Repo, "--commit", b.Commit, "--to", "build", "--workspace", "rightkit-aa", "--workspace", "rightkit-bb"}
		if !slices.Equal(c.Args, want) {
			return "", fmt.Errorf("wrong arguments %v", c.Args)
		}
		return "", errors.New("no passing tests for rightkit-aa")
	}
	refused(t, b.Crates([]string{"rightkit-bb", "rightkit-aa"}, false), "no passing tests")
	if called != 1 || b.published() != nil {
		t.Fatalf("calls %d, published %v", called, b.published())
	}
}

func TestGroupOnlyIndependentPackages(t *testing.T) {
	items := []Crate{{Name: "a"}, {Name: "b"}, {Name: "c", needs: []string{"b"}}, {Name: "d", needs: []string{"a"}}, {Name: "e", needs: []string{"c"}}}
	for _, want := range []int{2, 2, 1} {
		group := nextPackages(items)
		if len(group) != want {
			t.Fatalf("got %v, want next %d", group, want)
		}
		items = items[want:]
	}
}

// Cargo can resolve a versioned dev-dependency from a second package in a
// batch. A standalone package resolves it from the registry. Both directions
// must form a boundary, even though dev links do not order uploads.
func TestDevLinksSeparatePackagesWithoutReorderingUploads(t *testing.T) {
	const metadata = `{"packages":[
        {"name":"a","dependencies":[{"name":"b","kind":"dev","req":"^1.0"}]},
        {"name":"b","dependencies":[]},
        {"name":"c","dependencies":[{"name":"z","kind":"dev","req":"*"}]},
        {"name":"d","dependencies":[{"name":"a","kind":"dev"},{"name":"e","kind":"dev"}]},
        {"name":"e","dependencies":[{"name":"d","kind":"dev"}]}
    ]}`
	for _, names := range [][]string{{"a", "b"}, {"b", "a"}, {"d", "e"}, {"e", "d"}, {"a", "c", "b"}, {"d", "c", "a"}} {
		t.Run(strings.Join(names, "-"), func(t *testing.T) {
			crates, err := inOrder([]byte(metadata), names)
			if err != nil {
				t.Fatal(err)
			}
			var got []string
			for _, c := range crates {
				got = append(got, c.Name)
			}
			if !slices.Equal(got, names) {
				t.Fatalf("dev links changed upload order: %v, want %v", got, names)
			}
			if group := nextPackages(crates); len(group) != len(crates)-1 {
				t.Fatalf("first group %v, want %v", group, names[:len(names)-1])
			}
		})
	}
}

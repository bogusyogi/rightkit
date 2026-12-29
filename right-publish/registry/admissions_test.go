package registry

import (
	"encoding/json"
	"errors"
	"fmt"
	"slices"
	"strings"
	"testing"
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

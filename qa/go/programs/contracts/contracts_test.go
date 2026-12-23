// Package contracts_test drives the built rightkit-contracts on the fixtures in contracts/fixtures.
package contracts_test

import (
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/programs"
)

var categories = []string{"valid", "invalid", "semantic-invalid", "version-rejected"}

func TestMain(m *testing.M) { os.Exit(programs.Main(m)) }

func contracts(t *testing.T, args ...string) programs.Out {
	t.Helper()
	return programs.Run(t, exec.Command(programs.Path(t, "rightkit-contracts"), args...))
}

func fixtures(t *testing.T) string {
	return filepath.Join(programs.Repository(t), "contracts", "fixtures")
}

// names are the contracts the program itself knows, one "name version" a line.
func names(t *testing.T) []string {
	t.Helper()
	out := contracts(t, "list")
	var found []string
	for _, line := range strings.Split(strings.TrimSpace(out.Stdout), "\n") {
		if fields := strings.Fields(line); len(fields) == 2 {
			found = append(found, fields[0])
		}
	}
	if out.Code != 0 || len(found) == 0 {
		t.Fatalf("list: exit %d, %q %s", out.Code, out.Stdout, out.Stderr)
	}
	return found
}

func documents(t *testing.T, contract, category string) []string {
	t.Helper()
	found, err := filepath.Glob(filepath.Join(fixtures(t), contract, category, "*"))
	if err != nil {
		t.Fatal(err)
	}
	if !slices.ContainsFunc(found, func(path string) bool { return filepath.Ext(path) == ".json" }) {
		t.Errorf("%s/%s has no fixtures", contract, category)
	}
	return found
}

func TestEveryCategoryIsExercisedForEveryContract(t *testing.T) {
	known := names(t)
	for _, contract := range known {
		for _, category := range categories {
			documents(t, contract, category)
		}
	}
	folders, err := os.ReadDir(fixtures(t))
	if err != nil {
		t.Fatal(err)
	}
	for _, folder := range folders {
		if !folder.IsDir() {
			continue
		}
		if !slices.Contains(known, folder.Name()) {
			t.Errorf("fixtures for %s, a contract the program does not list", folder.Name())
		}
		inside, err := os.ReadDir(filepath.Join(fixtures(t), folder.Name()))
		if err != nil {
			t.Fatal(err)
		}
		for _, category := range inside {
			if category.IsDir() && !slices.Contains(categories, category.Name()) {
				t.Errorf("%s/%s is a category this test does not know", folder.Name(), category.Name())
			}
		}
	}
}

func TestValidatesEachValidFixture(t *testing.T) {
	for _, contract := range names(t) {
		for _, path := range documents(t, contract, "valid") {
			if out := contracts(t, "validate", contract, path); out.Code != 0 {
				t.Errorf("%s rejected with exit %d: %s", path, out.Code, out.Stderr)
			}
		}
	}
}

func TestRefusesAnIncompatibleMajorWithExitOne(t *testing.T) {
	path := filepath.Join(fixtures(t), "record-event", "version-rejected", "event-v2.json")
	out := contracts(t, "validate", "record-event", path)
	if out.Code != 1 || !strings.Contains(out.Stderr, "incompatible major version") {
		t.Errorf("exit %d, stderr %s", out.Code, out.Stderr)
	}
}

func TestCheckFixturesReportsAGreenTree(t *testing.T) {
	out := contracts(t, "check-fixtures", fixtures(t))
	if out.Code != 0 || !strings.Contains(out.Stdout, " fixtures, 0 failures") {
		t.Errorf("exit %d\nstdout: %s\nstderr: %s", out.Code, out.Stdout, out.Stderr)
	}
}

func TestUsageErrorsExitTwo(t *testing.T) {
	if out := contracts(t, "validate", "no-such-contract", "x.json"); out.Code != 2 {
		t.Errorf("exit %d", out.Code)
	}
}

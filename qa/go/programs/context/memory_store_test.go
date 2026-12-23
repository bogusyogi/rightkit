//go:build windows || linux || darwin

// Durable-memory journeys through `membrane memory <command>`. Each call is a new process against
// an isolated database, so only the store carries state between steps.
package context_test

import (
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/proc"
	"github.com/bogusyogi/rightkit/qa/go/programs"
)

const (
	bodyDeploy  = "Deploy checklist: freeze the release branch, run the smoke suite, then promote the canary build to production.\nCRLF\r\ninside and unicode caf\u00e9 \u2713 must survive exactly."
	bodyBilling = "Invoice reconciliation happens every Friday; mismatched ledger entries are escalated to the finance operations rota."
	bodyOncall  = "Pager rotation: the platform on-call engineer acknowledges incidents within five minutes and posts status in the incident channel."
)

type cortex struct {
	t                  testing.TB
	dir, home, db, bin string
}

func newCortex(t testing.TB) *cortex {
	t.Helper()
	dir := t.TempDir()
	home := filepath.Join(dir, "home")
	if err := os.Mkdir(home, 0o755); err != nil {
		t.Fatal(err)
	}
	return &cortex{t: t, dir: dir, home: home, db: filepath.Join(dir, "cortex.db"), bin: builtProgram(t)}
}

// exec is one `membrane memory ...` process on the store named with --db. Its working folder holds
// the fixture documents, against which checkpoint source references resolve. It returns errors so
// that concurrent writers can use it.
func (c *cortex) exec(db string, args ...string) (called, error) {
	command := proc.NewCommand(c.bin).Arg("memory").Args(args...).Args("--db", db).CurrentDir(c.dir)
	isolate(command, c.home)
	if err := guardIsolation(command.Environ(), c.home); err != nil {
		return called{}, err
	}
	return finished(contained(command, nil, programs.Limit))
}

func (c *cortex) runOn(db string, args ...string) called {
	c.t.Helper()
	out, err := c.exec(db, args...)
	if err != nil {
		c.t.Fatal(err)
	}
	return out
}

func (c *cortex) run(args ...string) called {
	c.t.Helper()
	return c.runOn(c.db, args...)
}

// ok fails the test unless the call exited 0.
func (c *cortex) ok(out called) called {
	c.t.Helper()
	if out.code != exitOK {
		c.t.Fatal(out)
	}
	return out
}

func (c *cortex) file(name, content string) string {
	c.t.Helper()
	path := filepath.Join(c.dir, name)
	if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
		c.t.Fatal(err)
	}
	return path
}

func (c *cortex) putArgs(name, scope, body string, extra ...string) []string {
	c.t.Helper()
	file := c.file("body-"+name+".txt", body)
	return append([]string{"put", name, "--scope", scope, "--tier", "semantic", "--file", file}, extra...)
}

func (c *cortex) put(name, scope, body string, extra ...string) called {
	c.t.Helper()
	return c.run(c.putArgs(name, scope, body, extra...)...)
}

func (c *cortex) get(id string) called {
	c.t.Helper()
	return c.run("get", id)
}

func (c *cortex) recallOn(db, query, limit string, extra ...string) []string {
	c.t.Helper()
	out := c.ok(c.runOn(db, append([]string{"recall", query, "-k", limit}, extra...)...))
	var ids []string
	// Hit lines are `score  scope  id`.
	for _, line := range strings.Split(out.stdout, "\n") {
		if fields := strings.Fields(line); len(fields) > 2 && !strings.HasPrefix(fields[0], "{") {
			ids = append(ids, fields[2])
		}
	}
	return ids
}

// recall asks the lexical arm only, so that ranking does not depend on an embedding model. An
// empty scope asks without one.
func (c *cortex) recall(query, scope string, extra ...string) []string {
	c.t.Helper()
	var args []string
	if scope != "" {
		args = []string{"--scope", scope}
	}
	args = append(args, "--arm", "lexical-only")
	return c.recallOn(c.db, query, "10", append(args, extra...)...)
}

// listedOn is the ids a `list` shows, sorted.
func (c *cortex) listedOn(db string, args ...string) []string {
	c.t.Helper()
	out := c.ok(c.runOn(db, append([]string{"list"}, args...)...))
	var ids []string
	for _, line := range strings.Split(out.stdout, "\n") {
		if fields := strings.Fields(line); len(fields) > 0 {
			ids = append(ids, fields[len(fields)-1])
		}
	}
	slices.Sort(ids)
	return ids
}

func (c *cortex) listed() []string {
	c.t.Helper()
	return c.listedOn(c.db)
}

// contents joins every file below dir and counts them. An unreadable export must not pass as
// one that holds nothing.
func contents(t testing.TB, dir string) (string, int) {
	t.Helper()
	var all strings.Builder
	files := 0
	err := filepath.WalkDir(dir, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() {
			return err
		}
		data, err := os.ReadFile(path)
		all.Write(data)
		all.WriteByte('\n')
		files++
		return err
	})
	if err != nil {
		t.Fatalf("read %s: %v", dir, err)
	}
	return all.String(), files
}

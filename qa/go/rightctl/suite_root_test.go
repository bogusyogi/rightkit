package rightctl

import (
	"context"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

func TestControllerUsesOneSuiteForLifecycleAndProductCalls(t *testing.T) {
	root := filepath.Join(t.TempDir(), "private suite")
	if err := os.Mkdir(root, 0700); err != nil {
		t.Fatal(err)
	}
	c := Config{App: "fixture", RightCtl: "right-ctl", SuiteRoot: root,
		Isolation: &Isolation{OwnerRoots: []string{t.TempDir()}, ScratchRoots: []string{root}}}
	for _, args := range [][]string{
		{"qa", "open", "--app", c.App, "--exe", "fixture-dev"},
		{"qa", "do", "--app", c.App}, {"qa", "state", "--app", c.App},
		{"qa", "restart", "--app", c.App}, {"qa", "close", "--app", c.App},
		{c.App, "doctor"}, {"run"},
	} {
		cmd, err := c.controller(context.Background(), args)
		if err != nil {
			t.Fatal(err)
		}
		if !slices.Equal(cmd.Args, append([]string{c.RightCtl, "--suite-root", root}, args...)) {
			t.Fatalf("wrong private suite for %v", args)
		}
		snapshot := Config{RightCtl: c.RightCtl}
		cmd, err = snapshot.controller(context.Background(), args)
		if err != nil || !slices.Equal(cmd.Args, append([]string{c.RightCtl}, args...)) {
			t.Fatalf("snapshot invocation changed for %v: %v", args, err)
		}
	}
	if got := c.SessionFolder(t); got != filepath.Join(root, "runtime", "control-fixture-owner", "session") {
		t.Fatal("session lookup used a different suite")
	}
}

func TestControllerRejectsAmbiguousOrUnverifiedSuite(t *testing.T) {
	scratch, owner := t.TempDir(), t.TempDir()
	i := &Isolation{OwnerRoots: []string{owner}, ScratchRoots: []string{scratch}}
	for _, root := range []string{"", "relative", owner, scratch + "-sibling", filepath.Dir(scratch)} {
		c := Config{SuiteRoot: root, Isolation: i}
		if _, err := c.controller(context.Background(), []string{"qa", "open"}); err == nil || root != "" && strings.Contains(err.Error(), root) {
			t.Fatal("unsafe suite accepted or disclosed")
		}
	}
	file := filepath.Join(scratch, "file")
	if err := os.WriteFile(file, nil, 0600); err != nil {
		t.Fatal(err)
	}
	for _, invalid := range []string{file, filepath.Join(scratch, "missing")} {
		if err := (Config{SuiteRoot: invalid, Isolation: i}).checkSuiteRoot(); err == nil {
			t.Fatal("invalid suite directory accepted")
		}
	}
	c := Config{SuiteRoot: scratch, Isolation: i}
	if _, err := c.controller(context.Background(), []string{"fixture", "doctor", "--suite-root", owner}); err == nil {
		t.Fatal("a product order overrode the private suite")
	}
}

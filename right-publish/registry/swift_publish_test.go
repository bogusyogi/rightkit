package registry

import (
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

// onAMac answers everything but git with step, which gets the folder it runs in. It gives the lines that ran.
func onAMac(b *swiftBench, step func(folder, line string) error) *[]string {
	var ran []string
	real := b.Run
	b.System = "darwin"
	b.Run = func(c Command) (string, error) {
		if c.Name == "git" {
			return real(c)
		}
		line := strings.Join(append([]string{c.Name}, c.Args...), " ")
		ran = append(ran, line)
		if tags := b.git("ls-remote", "--tags", "origin", "refs/tags/0.9.0"); tags != "" {
			b.t.Errorf("the tag was on origin before %q", line)
		}
		if len(c.Env) == 0 || strings.Contains(strings.Join(c.Env, "\n"), "SOME_TOKEN") {
			b.t.Errorf("%q was given the caller's secrets", line)
		}
		if c.Dir == b.Repo {
			b.t.Errorf("%q ran in the shared checkout", line)
		}
		return "", step(c.Dir, line)
	}
	return &ran
}

func change(folder string) error {
	return os.WriteFile(filepath.Join(folder, "swift", "RightKitSwift", "Sources", "A", "a.swift"), []byte("let a = 2\n"), 0o644)
}

func TestAMacBuildsAndTestsThenTags(t *testing.T) {
	t.Setenv("SOME_TOKEN", "s3cret")
	b := newSwiftBench(t)
	head := b.git("rev-parse", "HEAD")
	want := slices.Concat([]string{"pnpm install --filter rightkit-shared --frozen-lockfile --ignore-scripts", "node scripts/preflight.mjs --commit " + head}, swiftSteps, []string{"swift package describe --type json"})
	// Somebody else works in the shared checkout the whole time: another commit is out, and a file of the package has changes.
	b.write("other.txt", "x")
	b.commitAll()
	if err := change(b.Repo); err != nil {
		t.Fatal(err)
	}
	ran := onAMac(b, func(folder, _ string) error {
		text, err := os.ReadFile(filepath.Join(folder, "swift", "RightKitSwift", "Sources", "A", "a.swift"))
		if string(text) != "let a = 1\n" {
			t.Errorf("built %q, not the commit's own file", text)
		}
		return err
	})
	if err := b.Swift([]string{"publish", "--commit", head, "--check"}); err != nil {
		t.Fatal(err)
	}
	if said := b.git("ls-remote", "--tags", "origin") + b.git("tag", "-l"); said != "" || !slices.Equal(*ran, want) {
		t.Fatalf("a check made %q and ran %q", said, *ran)
	}
	if err := b.Swift([]string{"publish", "--commit", head}); err != nil {
		t.Fatal(err)
	}
	if got, tag := b.git("ls-remote", "--tags", "origin"), head+"\trefs/tags/0.9.0"; got != tag || !slices.Equal(*ran, slices.Concat(want, want)) {
		t.Fatalf("origin has %q, want %q, after %q", got, tag, *ran)
	}
	if left := b.git("worktree", "list"); strings.Contains(left, "\n") {
		t.Fatalf("a checkout is left: %s", left)
	}
}

func TestNothingIsTaggedWhenAGuardOrAStepFails(t *testing.T) {
	for name, one := range map[string]struct {
		before func(b *swiftBench)
		step   func(b *swiftBench, folder, line string) error
		want   string
	}{
		"a failed step":  {step: func(*swiftBench, string, string) error { return errors.New("one test failed") }, want: "one test failed"},
		"a file changed": {step: func(_ *swiftBench, folder, _ string) error { return change(folder) }, want: "after the builds and tests: the checkout has changes"},
		"another commit": {step: func(b *swiftBench, folder, _ string) error {
			b.git("-C", folder, "commit", "-q", "--allow-empty", "-m", "x")
			return nil
		}, want: "after the builds and tests: the checkout is not the requested commit"},
		"tagged meanwhile": {step: func(b *swiftBench, _, line string) error {
			if strings.HasPrefix(line, "swift package describe") {
				b.git("push", "-q", "origin", "HEAD:refs/tags/0.9.0")
			}
			return nil
		}, want: "after the builds and tests: tag 0.9.0 already exists on origin"},
		"no approval": {before: func(b *swiftBench) {
			other := b.approval()
			other["version"] = "0.8.0"
			b.approve(other)
		}, want: "no reviewer's approval"},
		"not a Mac":         {before: func(b *swiftBench) { b.System = "linux" }, want: "on a Mac"},
		"not on main":       {before: func(b *swiftBench) { b.commitAll() }, want: "is not on origin/main"},
		"the tag was taken": {before: func(b *swiftBench) { b.git("push", "-q", "origin", "HEAD:refs/tags/0.9.0") }, want: "already exists on origin"},
		"a push address":    {before: func(b *swiftBench) { b.git("config", "remote.origin.pushurl", "https://example.com/x.git") }, want: "push somewhere else"},
		"a push rewrite": {before: func(b *swiftBench) {
			b.git("config", "url.https://example.com/.pushInsteadOf", "https://github.com/")
		}, want: "push somewhere else"},
		"a second address": {before: func(b *swiftBench) {
			b.git("remote", "set-url", "--add", "--push", "origin", "https://github.com/"+swiftRepository+".git")
			b.git("remote", "set-url", "--add", "--push", "origin", "https://example.com/x.git")
		}, want: "push somewhere else"},
		"a rewrite of both ways": {before: func(b *swiftBench) {
			elsewhere := filepath.ToSlash(filepath.Join(b.t.TempDir(), "elsewhere.git"))
			b.git("clone", "-q", "--bare", b.origin, elsewhere)
			b.git("config", "--unset", "url."+b.origin+".insteadOf")
			b.git("config", "url."+elsewhere+".insteadOf", "https://github.com/"+swiftRepository+".git")
		}, want: "push somewhere else"},
	} {
		t.Run(name, func(t *testing.T) {
			b := newSwiftBench(t)
			onAMac(b, func(folder, line string) error {
				if one.step == nil {
					t.Errorf("%s ran although a guard fails", line)
					return nil
				}
				return one.step(b, folder, line)
			})
			if one.before != nil {
				one.before(b)
			}
			refused(t, b.Swift([]string{"publish", "--commit", b.git("rev-parse", "HEAD")}), one.want)
			if tags := b.git("tag", "-l"); tags != "" {
				t.Fatalf("tag %s was made here", tags)
			}
			if left := b.git("worktree", "list"); strings.Contains(left, "\n") {
				t.Fatalf("a checkout is left: %s", left)
			}
		})
	}
}

func TestTheBuildsAndTestsAreTheWorkflows(t *testing.T) {
	text, err := os.ReadFile(filepath.Join("..", "..", ".github", "workflows", "publish-swift.yml"))
	if err != nil {
		t.Fatal(err)
	}
	_, after, found := strings.Cut(strings.ReplaceAll(string(text), "\r\n", "\n"), "          set -euo pipefail\n          swift build\n")
	steps, _, _ := strings.Cut("swift build\n"+after, "\n      - name:")
	var lines []string
	for line := range strings.Lines(steps) {
		lines = append(lines, strings.TrimSpace(line))
	}
	if !found || !slices.Equal(lines, swiftSteps) {
		t.Fatalf("the workflow runs %q, a Mac %q", lines, swiftSteps)
	}
}

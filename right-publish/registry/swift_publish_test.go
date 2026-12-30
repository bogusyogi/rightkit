package registry

import (
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

// onAMac answers the builds and tests with step and lets git be git. It gives the steps that ran.
func onAMac(b *swiftBench, step func(line string) error) *[]string {
	var ran []string
	real := b.Run
	b.System = "darwin"
	b.Run = func(c Command) (string, error) {
		if c.Name == "git" {
			return real(c)
		}
		line := strings.Join(append([]string{c.Name}, c.Args...), " ")
		ran = append(ran, line)
		if tags := b.git("ls-remote", "--tags", "origin"); tags != "" {
			b.t.Errorf("a tag was on origin before %q: %s", line, tags)
		}
		if env := strings.Join(c.Env, "\n"); strings.Contains(env, "SOME_TOKEN") {
			b.t.Errorf("%q was given a secret", line)
		}
		return "", step(line)
	}
	return &ran
}

func TestAMacBuildsAndTestsThenTags(t *testing.T) {
	t.Setenv("SOME_TOKEN", "s3cret")
	b := newSwiftBench(t)
	head := b.git("rev-parse", "HEAD")
	ran := onAMac(b, func(string) error { return nil })
	if err := b.Swift([]string{"publish", "--commit", head, "--check"}); err != nil {
		t.Fatal(err)
	}
	if said := b.git("ls-remote", "--tags", "origin") + b.git("tag", "-l"); said != "" || !slices.Equal(*ran, swiftSteps) {
		t.Fatalf("a check made %q and ran %q", said, *ran)
	}
	if err := b.Swift([]string{"publish", "--commit", head}); err != nil {
		t.Fatal(err)
	}
	if got, want := b.git("ls-remote", "--tags", "origin"), head+"\trefs/tags/0.9.0"; got != want || len(*ran) != 2*len(swiftSteps) {
		t.Fatalf("origin has %q, want %q, after %q", got, want, *ran)
	}
	refused(t, b.Swift([]string{"publish", "--commit", head}), "already exists")
}

func TestNothingIsTaggedWhenAGuardOrAStepFails(t *testing.T) {
	for name, one := range map[string]struct {
		before func(b *swiftBench)
		step   func(b *swiftBench) error
		want   string
	}{
		"a failed step":     {nil, func(*swiftBench) error { return errors.New("one test failed") }, "one test failed"},
		"a file changed":    {nil, func(b *swiftBench) error { b.write("swift/RightKitSwift/Sources/A/a.swift", "let a = 2\n"); return nil }, "after the builds and tests: the checkout has changes"},
		"another commit":    {nil, func(b *swiftBench) error { b.git("commit", "-q", "--allow-empty", "-m", "x"); return nil }, "after the builds and tests: the checkout is not the requested commit"},
		"no approval":       {func(b *swiftBench) { other := b.approval(); other["version"] = "0.8.0"; b.approve(other) }, nil, "no reviewer's approval"},
		"not a Mac":         {func(b *swiftBench) { b.System = "linux" }, nil, "on a Mac"},
		"the tag was taken": {func(b *swiftBench) { b.git("push", "-q", "origin", "HEAD:refs/tags/0.9.0") }, nil, "already exists on origin"},
	} {
		t.Run(name, func(t *testing.T) {
			b := newSwiftBench(t)
			real := b.Run
			b.System = "darwin"
			if one.before != nil {
				one.before(b)
			}
			b.Run = func(c Command) (string, error) {
				if c.Name == "git" {
					return real(c)
				}
				if one.step == nil {
					t.Errorf("%s ran although a guard fails", c.Name)
					return "", nil
				}
				return "", one.step(b)
			}
			refused(t, b.Swift([]string{"publish", "--commit", b.git("rev-parse", "HEAD")}), one.want)
			if tags := b.git("tag", "-l"); tags != "" {
				t.Fatalf("tag %s was made here", tags)
			}
		})
	}
}

func TestAMacRunsWhatTheWorkflowRuns(t *testing.T) {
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

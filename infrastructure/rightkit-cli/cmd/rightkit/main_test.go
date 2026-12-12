package main

import (
	"strings"
	"testing"
)

func TestNormalizeDoorArgsEnforcesG17(t *testing.T) {
	for _, tc := range []struct {
		in   []string
		want string
	}{
		{[]string{"--to", "check", "--commit", "abc"}, "check"},
		{[]string{"--json", "--to", "check"}, "check"},
		{[]string{"--to=compile", "--workspace", "app"}, "compile"},
		{[]string{"--to", "ci"}, "ci"},
	} {
		got, err := normalizeDoorArgs(tc.in)
		if err != nil || len(got) == 0 || got[0] != tc.want {
			t.Fatalf("normalizeDoorArgs(%v) = %v, %v; want cmd %q", tc.in, got, err, tc.want)
		}
	}
	for _, bad := range [][]string{
		{"--to", "build"},
		{"--to=package"},
		{"--to", "dev"},
		{"--to"},
		{"check", "--to=compile"},
		{"check", "--to", "ci"},
	} {
		if _, err := normalizeDoorArgs(bad); err == nil {
			t.Fatalf("normalizeDoorArgs(%v) should fail under G17", bad)
		}
	}
}

func TestParseRefusesRetiredFlagsAndMalformedWorkspace(t *testing.T) {
	for _, bad := range [][]string{
		{"--unit", "cargo:foo"},
		{"--unit=cargo:foo"},
		{"--units-file", "u.json"},
		{"--units-file=u.json"},
		{"--no-broker"},
		{"--all-units-exception", "x"},
		{"--worktree"},
		{"--workspace"},
		{"--workspace="},
		{"--workspace", "--commit", "abc"},
	} {
		if _, err := parse(bad); err == nil {
			t.Fatalf("parse(%v) should refuse", bad)
		}
	}
	f, err := parse([]string{"--workspace", "core", "--workspace=desktop", "--commit=abc123"})
	if err != nil || len(f.workspaces) != 2 || f.workspaces[0] != "core" || f.workspaces[1] != "desktop" || f.commit != "abc123" {
		t.Fatalf("parse valid args: %+v %v", f, err)
	}
	if _, err := parse([]string{"--unit", "cargo:x"}); err == nil || !strings.Contains(err.Error(), "--workspace") {
		t.Fatalf("refusal should point caller to --workspace: %v", err)
	}
}

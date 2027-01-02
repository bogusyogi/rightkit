package observation

import (
	"path/filepath"
	"strings"
	"testing"
)

func TestOnlyAPassNeedsABaselineAndEachStateIsItsOwn(t *testing.T) {
	good := func() *Session {
		sum := strings.Repeat("a", 64)
		return &Session{Schema: Schema, App: "app", WorkerPID: 7, AppPID: 8, AppSHA256: sum, HelperSHA256: sum, Reset: "verified",
			Baselines: []string{"TestA"}, Profile: "snapshot", Close: Closed, Restore: Verified, Reopen: Opened}
	}
	read := func(s *Session, passed ...string) (*Session, error) {
		file := filepath.Join(t.TempDir(), "session.json")
		if err := s.Write(file); err != nil {
			t.Fatal(err)
		}
		return Read(file, "app", "verified", 7, []string{"TestA", "TestB"}, passed)
	}
	if s, err := read(good(), "TestA"); err != nil || s.Unqualified() != "" {
		t.Fatalf("a skipped or failed TestB voided the session: %v", err)
	}
	if _, err := read(good(), "TestA", "TestB"); err == nil {
		t.Fatal("TestB passed without a baseline")
	}
	separate := good()
	separate.Profile, separate.Restore, separate.Reopen = "isolated", Separate, NotRequired
	if s, err := read(separate, "TestA"); err != nil || s.Unqualified() != "" {
		t.Fatalf("an isolated session does not qualify: %v", err)
	}
	for name, change := range map[string]func(*Session){
		"close": func(s *Session) { s.Close = Unsuccessful }, "restore": func(s *Session) { s.Restore = Unsuccessful }, "reopen": func(s *Session) { s.Reopen = Unsuccessful },
	} {
		s := good()
		change(s)
		if got, err := read(s, "TestA"); err != nil || got.Unqualified() == "" {
			t.Errorf("a failed %s is lost or qualifies: %v", name, err)
		}
	}
	for name, change := range map[string]func(*Session){
		"twice": func(s *Session) { s.Baselines = []string{"TestA", "TestA"} }, "stranger": func(s *Session) { s.Baselines = append(s.Baselines, "TestZ") },
		"no profile": func(s *Session) { s.Profile = "" }, "no reopen": func(s *Session) { s.Reopen = "" }, "no restore": func(s *Session) { s.Restore = "" },
		// Receipts of runs that read the owner's data.
		"unchanged": func(s *Session) { s.Restore = "unchanged" }, "an older record": func(s *Session) { s.Schema = "rightkit.journey-session/2" },
	} {
		s := good()
		change(s)
		if _, err := read(s, "TestA"); err == nil {
			t.Errorf("%s: accepted", name)
		}
	}
}

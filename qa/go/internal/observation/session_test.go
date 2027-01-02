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
			Baselines: []string{"TestA"}, Profile: Isolated, Close: Closed, Restore: Separate, Reopen: NotRequired}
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
	for name, change := range map[string]func(*Session){
		"restore": func(s *Session) { s.Restore, s.Reopen = Unsuccessful, NotChecked },
		"close":   func(s *Session) { s.Close, s.Restore, s.Reopen = Unsuccessful, Unsuccessful, NotChecked },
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
		// Facts that cannot be true together.
		"a copy of the owner's data": func(s *Session) { s.Profile, s.Restore, s.Reopen = "snapshot", Verified, Opened },
		"a copy called separate":     func(s *Session) { s.Profile = "snapshot" },
		"a failed copy":              func(s *Session) { s.Profile, s.Restore, s.Reopen = "snapshot", Unsuccessful, NotChecked },
		"verified while isolated":    func(s *Session) { s.Restore = Verified },
		"separate but not closed":    func(s *Session) { s.Close = Unsuccessful },
		"separate and reopened":      func(s *Session) { s.Reopen = Opened },
		"separate, reopen unknown":   func(s *Session) { s.Reopen = NotChecked },
		"failed but not required":    func(s *Session) { s.Restore = Unsuccessful },
	} {
		s := good()
		change(s)
		if _, err := read(s, "TestA"); err == nil {
			t.Errorf("%s: accepted", name)
		}
	}
}

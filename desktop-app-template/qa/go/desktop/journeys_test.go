package desktop

import (
	"flag"
	"fmt"
	"github.com/bogusyogi/rightapp/qa/internal/testapp"
	"github.com/bogusyogi/rightkit/qa/go/journeys"
	"github.com/bogusyogi/rightkit/qa/go/rightctl"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

const arm = "RIGHTAPP_QA"

var app *testapp.Run
var suite *rightctl.Suite

func TestMain(m *testing.M) {
	flag.Parse()
	journeys.RefuseTimeout(arm)
	if !journeys.Armed(arm) {
		os.Exit(m.Run())
	}
	var err error
	app, err = testapp.New(true)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	suite = rightctl.NewSuite(rightctl.Config{
		App: "rightapp-dev", RightCtl: app.Ctl, AppExe: app.Exe,
		EvidenceRoot: app.Evidence, Window: "main", SuiteRoot: app.Scratch,
		Isolation: &rightctl.Isolation{OwnerRoots: app.Owners, ScratchRoots: []string{app.Scratch}},
	})
	code := suite.Run(m)
	// A failed or unconfirmed close retains the private folder for inspection.
	if code == 0 {
		if err = app.Cleanup(); err != nil {
			fmt.Fprintln(os.Stderr, "private cleanup:", err)
			code = 1
		}
	} else {
		fmt.Fprintln(os.Stderr, "private tester retained after failure:", app.Scratch)
	}
	os.Exit(code)
}
func TestPrivateExecutable(t *testing.T) {
	dir := t.TempDir()
	for _, tc := range []struct {
		name, contents string
		accepted       bool
	}{
		{"rightapp", "RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT", false},
		{"rightapp-dev", "production", false},
		{"rightapp-dev", "RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT", true},
	} {
		path := filepath.Join(dir, tc.name)
		if err := os.WriteFile(path, []byte(tc.contents), 0700); err != nil {
			t.Fatal(err)
		}
		if got := testapp.PrivateExecutable(path) == nil; got != tc.accepted {
			t.Errorf("%s accepted=%v want %v", tc.name, got, tc.accepted)
		}
	}
}

const (
	legal      = `[data-testid="onboarding-legal"]`
	agree      = legal + " .rk-legal-gate__agree"
	individual = `input[name="rk-legal-gate-eligibility"][value="individual"]`
	checkbox   = ".rk-legal-gate__checkbox-row input"
	finish     = `[data-testid="onboarding"] footer button:last-child`
	platform   = `[data-testid="platform"]`
	doctor     = `[data-testid="run-doctor"]`
	result     = `[data-testid="doctor"]`
)

func open(t *testing.T, id string) *rightctl.Session {
	t.Helper()
	journeys.Gate(t, arm, "private tester not requested")
	s, _ := suite.Session(t, id)
	s.RequireHealth()
	t.Cleanup(func() {
		failedBeforeReset := t.Failed()
		s.RequireHealth()
		s.Prove().Actor().Restart()
		s.RequireHealth()
		// Verify the state actually retained across restart before certifying it.
		receipt, err := os.ReadFile(filepath.Join(app.Scratch, "data", "legal-receipt.json"))
		if os.IsNotExist(err) {
			s.See(legal)
			s.None(platform, "platform must wait for agreement")
		} else {
			if err != nil || !strings.Contains(string(receipt), "individual") {
				t.Fatalf("invalid receipt: %v", err)
			}
			settings, e := os.ReadFile(filepath.Join(app.Scratch, "data", "settings.json"))
			if e != nil || !strings.Contains(string(settings), "onboarding.state") || !strings.Contains(string(settings), "legal") {
				t.Fatalf("invalid onboarding state: %v", e)
			}
			s.See(platform)
			s.None(legal, "accepted agreement must stay absent")
		}
		if failedBeforeReset {
			s.RecoveryVerified()
		} else {
			s.BaselineVerified()
		}
	})
	return s
}
func mainView(t *testing.T, s *rightctl.Session) {
	t.Helper()
	s.Until("root renders", 30*time.Second, func() bool {
		for _, v := range s.Texts("#root") {
			if strings.TrimSpace(v) != "" {
				return true
			}
		}
		return false
	})
	s.Until("legal agreement or platform appears", 30*time.Second, func() bool {
		return s.Count(legal) > 0 || s.Count(platform) > 0
	})
	if s.Count(legal) > 0 {
		a := s.Prove().Actor()
		a.Click(individual)
		s.Wait(individual, "checked", 30*time.Second)
		a.Click(checkbox)
		s.Wait(checkbox, "checked", 30*time.Second)
		a.Click(agree)
		s.Gone(legal)
		a.Click(finish)
	}
	s.See(platform)
}
func TestLaunch(t *testing.T) {
	s := open(t, "J-002")
	mainView(t, s)
	s.Until("native platform renders", 30*time.Second, func() bool {
		for _, v := range s.Texts(platform) {
			if strings.TrimSpace(v) != "" {
				return true
			}
		}
		return false
	})
	s.Prove().Actor().Click(doctor)
	s.Until("supervised engine answers doctor", 30*time.Second, func() bool {
		for _, v := range s.Texts(result) {
			if strings.Contains(v, "rightapp-engine") {
				return true
			}
		}
		return false
	})
}
func TestFirstRun(t *testing.T) {
	s := open(t, "J-003")
	s.See(legal)
	receipt := filepath.Join(app.Scratch, "data", "legal-receipt.json")
	if _, err := os.Stat(receipt); !os.IsNotExist(err) {
		t.Fatalf("new run must have no receipt: %v", err)
	}
	mainView(t, s)
	raw, err := os.ReadFile(receipt)
	if err != nil || !strings.Contains(string(raw), "individual") {
		t.Fatalf("invalid receipt: %v", err)
	}
	settings, err := os.ReadFile(filepath.Join(app.Scratch, "data", "settings.json"))
	if err != nil || !strings.Contains(string(settings), "onboarding.state") || !strings.Contains(string(settings), "legal") {
		t.Fatalf("invalid settings: %v", err)
	}
	s.Prove().Actor().Restart()
	s.RequireHealth()
	s.See(platform)
	s.None(legal, "accepted agreement must not return on restart")
}
func TestManifest(t *testing.T) {
	root, err := filepath.Abs("../../..")
	if err != nil {
		t.Fatal(err)
	}
	journeys.RequireFolders(t, root, "qa/go", map[string]string{"internal": "shared private tester setup"})
}

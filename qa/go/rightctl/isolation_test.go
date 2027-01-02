package rightctl

import (
	"errors"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/internal/observation"
)

// isolated gives c a private suite folder, and an owner root that is not there, and names its programs as the runner does.
func isolated(t testing.TB, c Config) Config {
	t.Helper()
	c.SuiteRoot = t.TempDir()
	for env, path := range map[string]string{observation.AppEnv: c.AppExe, observation.HelperEnv: c.RightCtl} {
		if sum, err := observation.Digest(path); err == nil {
			t.Setenv(env, sum+",")
		}
	}
	c.Isolation = &Isolation{OwnerRoots: []string{filepath.Join(t.TempDir(), "owner")}, ScratchRoots: []string{c.SuiteRoot}}
	return c
}

// An owner root that no one can open, that changes, or that is a link gives the same answer: nobody looked.
func TestTheOwnersDataIsNeverTouched(t *testing.T) {
	parent, scratch := t.TempDir(), t.TempDir()
	owner := filepath.Join(parent, "owner")
	p := Isolation{OwnerRoots: []string{owner}, ScratchRoots: []string{scratch}}
	accepted := func(what string) {
		t.Helper()
		if bound, err := p.bind(); err != nil || !same(bound) {
			t.Errorf("%s: the owner root was looked at: %v", what, err)
		}
	}
	accepted("absent")
	if err := os.Mkdir(owner, 0o700); err != nil {
		t.Fatal(err)
	}
	accepted("created")
	if err := os.WriteFile(filepath.Join(owner, "state"), []byte("private"), 0o600); err != nil {
		t.Fatal(err)
	}
	accepted("written")
	// Neither the folder nor its parent can be opened, listed or, for the folder, asked about.
	if runtime.GOOS != "windows" && os.Getuid() != 0 {
		if err := os.Chmod(parent, 0); err != nil {
			t.Fatal(err)
		}
		_, err := os.Lstat(owner)
		accepted("closed to us")
		if chmod := os.Chmod(parent, 0o700); chmod != nil {
			t.Fatal(chmod)
		}
		if !os.IsPermission(err) {
			t.Fatalf("the owner root was still open to this test: %v", err)
		}
	}
	if err := os.RemoveAll(owner); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(scratch, owner); err == nil {
		accepted("a link")
	}
}

func TestOverlappingAndUnclearRootsAreRefused(t *testing.T) {
	owner, scratch := t.TempDir(), t.TempDir()
	file, inside := filepath.Join(scratch, "file"), filepath.Join(owner, "run")
	if err := os.WriteFile(file, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	for name, p := range map[string]Isolation{
		"no owner":               {ScratchRoots: []string{scratch}},
		"no scratch":             {OwnerRoots: []string{owner}},
		"the same":               {OwnerRoots: []string{owner}, ScratchRoots: []string{owner}},
		"scratch inside":         {OwnerRoots: []string{owner}, ScratchRoots: []string{inside}},
		"owner inside":           {OwnerRoots: []string{filepath.Join(scratch, "app")}, ScratchRoots: []string{scratch}},
		"the second one":         {OwnerRoots: []string{owner}, ScratchRoots: []string{scratch, inside}},
		"a relative owner":       {OwnerRoots: []string{"owner"}, ScratchRoots: []string{scratch}},
		"an owner with a detour": {OwnerRoots: []string{owner + string(filepath.Separator) + ".." + string(filepath.Separator) + "x"}, ScratchRoots: []string{scratch}},
		"a scratch file":         {OwnerRoots: []string{owner}, ScratchRoots: []string{file}},
		"an absent scratch":      {OwnerRoots: []string{owner}, ScratchRoots: []string{filepath.Join(scratch, "absent")}},
	} {
		if _, err := p.bind(); err == nil {
			t.Errorf("%s: accepted", name)
		} else if strings.Contains(err.Error(), owner) || strings.Contains(err.Error(), scratch) {
			t.Errorf("%s: the refusal names a path", name)
		}
	}
	if left, err := os.ReadDir(owner); err != nil || len(left) != 0 {
		t.Errorf("a refused root was written to: %d entries, %v", len(left), err)
	}
	// A link beside the scratch folder that leads into the owner's data.
	link := filepath.Join(t.TempDir(), "link")
	if err := os.Symlink(owner, link); err != nil {
		t.Skipf("symlinks unavailable: %v", err)
	}
	for _, scratch := range []string{link, filepath.Join(link, "run")} {
		if _, err := (&Isolation{OwnerRoots: []string{owner}, ScratchRoots: []string{scratch}}).bind(); err == nil {
			t.Error("a link into the owner's data was accepted")
		}
	}
}

// A folder put in the place of the private one is not that folder, whatever its name and its file number.
func TestAReplacedPrivateFolderIsNoticed(t *testing.T) {
	for name, replace := range map[string]func(scratch string) error{
		"untouched": func(string) error { return nil },
		"gone":      os.RemoveAll,
		"made anew": func(scratch string) error { return errors.Join(os.RemoveAll(scratch), os.Mkdir(scratch, 0o700)) },
		"swapped for a copy with the same mark": func(scratch string) error {
			old := scratch + "-old"
			if err := errors.Join(os.Rename(scratch, old), os.Mkdir(scratch, 0o700)); err != nil {
				return err
			}
			marks, err := os.ReadDir(old)
			if err != nil || len(marks) != 1 {
				return errors.Join(err, errors.New("not one mark"))
			}
			return os.WriteFile(filepath.Join(scratch, marks[0].Name()), nil, 0o600)
		},
	} {
		scratch := filepath.Join(t.TempDir(), "scratch")
		if err := os.Mkdir(scratch, 0o700); err != nil {
			t.Fatal(err)
		}
		bound, err := (&Isolation{OwnerRoots: []string{t.TempDir()}, ScratchRoots: []string{scratch}}).bind()
		if err != nil {
			t.Fatal(err)
		}
		if err := replace(scratch); err != nil {
			t.Fatal(err)
		}
		if same(bound) != (name == "untouched") {
			t.Errorf("%s: taken for the same folder: %v", name, same(bound))
		}
	}
}

// Nothing is made or read before every path is judged: not the evidence folder, not the event log.
func TestARefusedSessionTouchesNothing(t *testing.T) {
	program, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	evidence, owner := t.TempDir(), t.TempDir()
	good := isolated(t, Config{App: "app", RightCtl: program, AppExe: program, EvidenceRoot: evidence})
	good.Isolation.OwnerRoots = []string{owner}
	good.EventLog = filepath.Join(good.SuiteRoot, "events.jsonl")
	if err := good.admit(); err != nil {
		t.Fatalf("a good session is refused: %v", err)
	}
	for name, change := range map[string]func(*Config){
		"on a copy of the owner's data": func(c *Config) { c.Isolation = nil },
		"evidence in the owner's data":  func(c *Config) { c.EvidenceRoot = filepath.Join(owner, "evidence") },
		"the owner's event log":         func(c *Config) { c.EventLog = filepath.Join(owner, "events.jsonl") },
		"an event log elsewhere":        func(c *Config) { c.EventLog = filepath.Join(evidence, "events.jsonl") },
		"the owner's app":               func(c *Config) { c.AppExe = filepath.Join(owner, "app") },
		"a relative program":            func(c *Config) { c.RightCtl = "right-ctl" },
		"no evidence folder":            func(c *Config) { c.EvidenceRoot = "" },
		"no suite folder":               func(c *Config) { c.SuiteRoot = "" },
	} {
		c := good
		change(&c)
		run, done := &journey{TB: t}, make(chan struct{})
		go func() {
			defer close(done)
			begin(run, c, "journey")
		}()
		<-done
		if !run.failed {
			t.Errorf("%s: a session began", name)
		}
	}
	// A leaf that leads into the owner's data, under folders that are the tester's.
	log, child := good.EventLog, filepath.Join(evidence, "journey")
	if os.Symlink(filepath.Join(owner, "events.jsonl"), log) == nil && os.Symlink(owner, child) == nil {
		for name, c := range map[string]Config{"the event log is a link": good, "the evidence folder is a link": func() Config { c := good; c.EventLog = ""; return c }()} {
			run, done := &journey{TB: t}, make(chan struct{})
			go func() {
				defer close(done)
				begin(run, c, "journey")
			}()
			<-done
			if !run.failed {
				t.Errorf("%s: a session began", name)
			}
		}
		if err := os.Remove(child); err != nil {
			t.Fatal(err)
		}
	}
	for _, folder := range []string{evidence, owner} {
		if left, err := os.ReadDir(folder); err != nil || len(left) != 0 {
			t.Errorf("a refused session left %d entries, %v", len(left), err)
		}
	}
}

func TestASessionOnACopyOfTheOwnersDataIsRefusedBeforeRightCtl(t *testing.T) {
	program, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	log := filepath.Join(t.TempDir(), "calls")
	t.Setenv(calls, log)
	s := &Session{t: t, config: Config{App: "app", RightCtl: program, AppExe: program}}
	if err := s.launch(); err == nil || !strings.Contains(err.Error(), "copy of the owner's data") {
		t.Fatalf("launched: %v", err)
	}
	if _, err := os.Stat(log); !os.IsNotExist(err) {
		t.Fatal("right-ctl was asked")
	}
}

func TestOnlyAFileTheRunnerNamedIsApproved(t *testing.T) {
	const env = "RK_TEST_APPROVED"
	for given, want := range map[string]bool{"": false, ",": false, "other,": false, "sum,": true, "other,code": true} {
		t.Setenv(env, given)
		if approved(env, "sum", "code") != want || approved(env, "", "") {
			t.Errorf("%q: not %v, or a file without a digest passed", given, want)
		}
	}
}

// Made-up files stand for the programs: a start that got past the check would have to run one.
func TestAProgramThatGateDidNotStoreIsNeverStarted(t *testing.T) {
	folder := t.TempDir()
	file := func(name string) string {
		path := filepath.Join(folder, name)
		if err := os.WriteFile(path, []byte(name), 0o700); err != nil {
			t.Fatal(err)
		}
		return path
	}
	c := isolated(t, Config{App: "app", RightCtl: file("right-ctl"), AppExe: file("app"), EvidenceRoot: t.TempDir()})
	if _, err := c.stored(); err != nil {
		t.Fatalf("the stored programs are refused: %v", err)
	}
	app, helper := os.Getenv(observation.AppEnv), os.Getenv(observation.HelperEnv)
	for name, named := range map[string][2]string{
		"a run by hand":     {"", ""},
		"another app":       {helper, helper},
		"another right-ctl": {app, app},
	} {
		t.Setenv(observation.AppEnv, named[0])
		t.Setenv(observation.HelperEnv, named[1])
		s := &Session{t: t, config: c}
		if err := s.launch(); err == nil || !strings.Contains(err.Error(), "not a file that Gate stored") || s.open {
			t.Errorf("%s: %v", name, err)
		}
	}
}

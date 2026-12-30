package rightctl

import (
	"errors"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"
)

func TestWhatAPersonCouldSeeEndsTheHiddenApp(t *testing.T) {
	var ended []int
	kill := func(pid int) { ended = append(ended, pid) }
	quiet := func(_ string, ready func(), _ func(sighting), stop <-chan struct{}) error {
		ready()
		<-stop
		return nil
	}
	b, err := startBehind("/app", quiet, kill)
	if err != nil || b.fault() != nil || b.end() != nil || b.end() != nil || len(ended) != 0 {
		t.Fatalf("a run that shows nothing: %v, %v, ended %v", err, b.fault(), ended)
	}

	shows := func(folder string, ready func(), see func(sighting), stop <-chan struct{}) error {
		ready()
		see(sighting{42, "a window of 64x10"})
		see(sighting{43, "in front"})
		<-stop
		return nil
	}
	if b, err = startBehind("/app", shows, kill); err != nil {
		t.Fatal(err)
	}
	if err := b.end(); err == nil || !strings.Contains(err.Error(), "64x10 (process 42)") {
		t.Fatalf("got %v, want the first sighting", err)
	}
	if len(ended) != 2 || ended[0] != 42 || ended[1] != 43 {
		t.Fatalf("ended %v, want both programs", ended)
	}
}

func TestAScreenThatIsNotWatchedFailsTheSession(t *testing.T) {
	broken := errors.New("no window list")
	if _, err := startBehind("/app", func(string, func(), func(sighting), <-chan struct{}) error { return broken }, nil); !errors.Is(err, broken) {
		t.Fatalf("a watch that never began: %v", err)
	}
	b, err := startBehind("/app", func(_ string, ready func(), _ func(sighting), _ <-chan struct{}) error { ready(); return nil }, nil)
	if err != nil {
		t.Fatal(err)
	}
	<-b.done
	if b.fault() == nil || b.end() == nil {
		t.Fatal("a watch that ended by itself must fail the session")
	}
	var none *behind
	if none.fault() != nil || none.end() != nil {
		t.Fatal("where nobody watches there is no fault")
	}
}

func TestTheAppsFolderIsItsWholeBundle(t *testing.T) {
	root, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	bundle := filepath.Join(root, "A.app")
	for exe, want := range map[string]string{
		filepath.Join(bundle, "Contents", "MacOS", "a"):                                                  bundle,
		filepath.Join(bundle, "Contents", "Library", "LoginItems", "Menu.app", "Contents", "MacOS", "m"): bundle,
		filepath.Join(root, "release", "a"):                                                              filepath.Join(root, "release"),
	} {
		if err := os.MkdirAll(filepath.Dir(exe), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(exe, nil, 0o755); err != nil {
			t.Fatal(err)
		}
		if got := appFolder(exe); got != want {
			t.Errorf("%s: %s, want %s", exe, got, want)
		}
	}
}

// The real watch of this system, over a folder that no program runs from.
func TestTheRealWatchStartsAndSeesNothingOfAnAppThatIsNotThere(t *testing.T) {
	if watchScreen == nil {
		t.Skipf("no screen is watched on %s", runtime.GOOS)
	}
	b, err := stayBehind(filepath.Join(t.TempDir(), "nobody"))
	if err != nil {
		t.Skipf("this login has no screen: %v", err)
	}
	time.Sleep(300 * time.Millisecond)
	if err := b.end(); err != nil {
		t.Fatal(err)
	}
}

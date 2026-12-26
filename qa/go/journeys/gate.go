package journeys

// What a journey's test program and a release suite share: the app's switch that arms them and what counts as blocked.

import (
	"flag"
	"fmt"
	"os"
	"testing"
)

// Armed says whether env, the app's switch for journeys, is 1.
func Armed(env string) bool { return os.Getenv(env) == "1" }

// Gate skips a journey as blocked unless env is 1; why says what the journeys act on. A test value that cannot skip
// panics.
func Gate(t interface {
	Helper()
	Logf(string, ...any)
}, env, why string) {
	t.Helper()
	if Armed(env) {
		return
	}
	blocked := "BLOCKED: " + why + "; set " + env + "=1"
	skipper, ok := t.(interface{ Skip(...any) })
	if !ok {
		panic(blocked)
	}
	skipper.Skip(blocked)
}

// Block ends a test that cannot check the app: a failure when env arms the journeys, a skip when it does not.
func Block(t testing.TB, env, why string) {
	t.Helper()
	if Armed(env) {
		t.Fatal("BLOCKED: " + why)
	}
	t.Skip("BLOCKED: " + why)
}

// Unit is one journey of a release suite.
type Unit struct {
	Name string
	Run  func(*testing.T)
}

// RunSuite runs units one after another as parts of t. It fails unless env is 1, and when a unit skips itself.
func RunSuite(t *testing.T, env, why string, units []Unit) {
	t.Helper()
	if !Armed(env) {
		t.Fatal("BLOCKED: the release suite did not run: " + why + "; set " + env + "=1")
	}
	for _, unit := range units {
		skipped := false
		t.Run(unit.Name, func(t *testing.T) {
			t.Cleanup(func() { skipped = t.Skipped() })
			unit.Run(t)
		})
		if skipped {
			t.Errorf("%s did not run and pass: it was skipped", unit.Name)
		}
	}
}

// RefuseTimeout ends a test program whose journeys env arms while -test.timeout is set: a binary killed by its timeout
// closes no session and restores neither the owner's data nor the clipboard. Call it in TestMain after flag.Parse.
func RefuseTimeout(env string) {
	timeout := flag.Lookup("test.timeout")
	if Armed(env) && (timeout == nil || timeout.Value.String() != "0s") {
		fmt.Fprintln(os.Stderr, "BLOCKED: run these journeys with -test.timeout=0 (go test -timeout=0). A test binary "+
			"killed by its timeout closes no session and restores neither the owner's data nor the clipboard. "+
			"Nothing was touched.")
		os.Exit(1)
	}
}

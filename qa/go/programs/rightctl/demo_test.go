// Package rightctl_test drives the built right-ctl with a shared folder of its own and no host running.
package rightctl_test

import (
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/programs"
)

var demoTools = []string{"demo.act", "demo.apps", "demo.batch", "demo.end", "demo.request", "demo.snapshot"}

func TestMain(m *testing.M) { os.Exit(programs.Main(m)) }

func rightCtl(t *testing.T, args ...string) programs.Out {
	t.Helper()
	args = append([]string{"--suite-root", t.TempDir()}, args...)
	return programs.Run(t, exec.Command(programs.Path(t, "right-ctl"), args...))
}

// refused is an order that must fail and name one of codes.
func refused(t *testing.T, codes []string, args ...string) {
	t.Helper()
	out := rightCtl(t, args...)
	if out.Code == 0 || !slices.ContainsFunc(codes, func(code string) bool { return strings.Contains(out.Stderr, code) }) {
		t.Errorf("%v: exit %d, want a refusal with one of %q: %s", args, out.Code, codes, out.Stderr)
	}
}

// The TestDemo tests need a right-ctl built with the crate's demo feature.

func TestDemoToolsListsTheSixDemoToolsAndNothingElse(t *testing.T) {
	out := rightCtl(t, "demo", "--tools")
	var tools []struct {
		Name string `json:"name"`
	}
	if err := json.Unmarshal([]byte(out.Stdout), &tools); err != nil || out.Code != 0 {
		t.Fatalf("exit %d, %v: %s %s", out.Code, err, out.Stdout, out.Stderr)
	}
	var names []string
	for _, tool := range tools {
		names = append(names, tool.Name)
	}
	slices.Sort(names)
	if !slices.Equal(names, demoTools) {
		t.Errorf("tools: %q", names)
	}
}

func TestDemoRefusesAnUnknownVerbBeforeAnyConnection(t *testing.T) {
	refused(t, []string{"unknown_tool", "tool_not_allowed"}, "demo", "eval", "js=1")
}

func TestDemoCallWithNoHostRunningFailsWithATypedError(t *testing.T) {
	refused(t, []string{`"error"`}, "demo", "apps")
}

func TestDemoRefusesABatchOverTheStepLimitLocally(t *testing.T) {
	steps := make([]map[string]string, 21)
	for i := range steps {
		steps[i] = map[string]string{"ref": "e", "op": "click"}
	}
	args, err := json.Marshal(map[string]any{"token": "t", "steps": steps})
	if err != nil {
		t.Fatal(err)
	}
	refused(t, []string{"invalid_arguments"}, "demo", "batch", string(args))
}

// The TestDefault tests need the default build.

func TestDefaultBuildListsNoneOfTheDemoTools(t *testing.T) {
	// "demo" is an ordinary app name here, and "<app>.batch" an ordinary tool of any app: only the
	// other names prove the demo set is absent.
	out := rightCtl(t, "demo", "--tools")
	if out.Code != 0 || !strings.Contains(out.Stdout, `"demo.`) {
		t.Fatalf("no tool list to look at: exit %d, %s %s", out.Code, out.Stdout, out.Stderr)
	}
	for _, name := range demoTools {
		if name != "demo.batch" && strings.Contains(out.Stdout, `"`+name+`"`) {
			t.Errorf("%s in a default build", name)
		}
	}
}

func TestDefaultBuildNeverNamesTheFixtureApp(t *testing.T) {
	out := rightCtl(t, "demo", "request", "app=app.orthiclabs.demo-fixture", "agent_name=x")
	if out.Stdout+out.Stderr == "" {
		t.Fatal("no answer to look at")
	}
	for _, name := range []string{"demo-fixture", "rightkit.agent.demo"} {
		if strings.Contains(out.Stdout+out.Stderr, name) {
			t.Errorf("a default build names %s: %s%s", name, out.Stdout, out.Stderr)
		}
	}
}

// A dev entry that would work on the owner's data is refused before it is started and before a session folder is made. None
// of these files can run, so an order that got as far as the start says so.
func TestDefaultQaOpenRefusesADevEntryWithoutItsOwnFolder(t *testing.T) {
	entry := func(text string) string {
		path := filepath.Join(t.TempDir(), "fixture-dev")
		if err := os.WriteFile(path, []byte(text), 0o600); err != nil {
			t.Fatal(err)
		}
		return path
	}
	const isolated = `no program {"mode":"isolated","restore_required":false,"pending":false}`
	for name, c := range map[string]struct {
		entry  string
		sum    string
		shared bool
		says   string
		folder bool
	}{
		"works on the owner's data": {entry(`{"mode":"snapshot","restore_required":true}`), "", false, "no folder of its own", false},
		"in the shared folder":      {entry(isolated), "", true, "a session needs its own folder", false},
		"isolated":                  {entry(isolated), "", false, "cannot start", true},
		"another file than named":   {entry(isolated), strings.Repeat("0", 64), false, "not the file this session was given", false},
	} {
		suite := t.TempDir()
		data, err := os.ReadFile(c.entry)
		if err != nil {
			t.Fatal(err)
		}
		if c.sum == "" {
			c.sum = fmt.Sprintf("%x", sha256.Sum256(data))
		}
		args := []string{"qa", "open", "--app", "fixture", "--exe", c.entry, "--sha256", c.sum}
		if !c.shared {
			args = append([]string{"--suite-root", suite}, args...)
		}
		cmd := exec.Command(programs.Path(t, "right-ctl"), args...)
		// The user's own folder, for this process: the real one is never named.
		if c.shared {
			cmd.Env = append(os.Environ(), "RIGHTKIT_SUITE_ROOT="+suite)
		}
		out := programs.Run(t, cmd)
		if out.Code == 0 || !strings.Contains(out.Stdout+out.Stderr, c.says) {
			t.Errorf("%s: exit %d, want %q: %s%s", name, out.Code, c.says, out.Stdout, out.Stderr)
		}
		_, err = os.Stat(filepath.Join(suite, "runtime", "control-fixture-owner"))
		if made := err == nil; made != c.folder {
			t.Errorf("%s: a session folder was made: %v", name, made)
		}
	}
}

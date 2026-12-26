package canonicaleval

import (
	"errors"
	"os"
	"os/exec"
	"strings"
	"testing"
)

// mainArgs makes this test program score-canonical-eval: its value is the arguments, one a line.
const mainArgs = "RK_CANONICAL_EVAL_ARGS"

func TestMain(m *testing.M) {
	if args, set := os.LookupEnv(mainArgs); set {
		os.Args = append([]string{"score-canonical-eval"}, strings.Split(args, "\n")...)
		Main("made-up_v9")
		os.Exit(0)
	}
	os.Exit(m.Run())
}

// runMain runs the program and returns its exit code and what it printed.
func runMain(t *testing.T, args ...string) (int, string) {
	t.Helper()
	program, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	command := exec.Command(program)
	command.Env = append(os.Environ(), mainArgs+"="+strings.Join(args, "\n"))
	printed, err := command.CombinedOutput()
	var exit *exec.ExitError
	if errors.As(err, &exit) {
		return exit.ExitCode(), string(printed)
	}
	if err != nil {
		t.Fatal(err)
	}
	return 0, string(printed)
}

func TestTheProgramScoresUnderItsCallersCorpusName(t *testing.T) {
	opts := corpus(t, `{"c1": {"ground_truth": "hello there", "group": "g"}}`,
		`[{"clip_id": "c1", "hyp": "hello there", "dur_s": 1, "elapsed_s": 1}]`)
	code, printed := runMain(t, "--corpus", opts.Corpus, "--hyps", opts.Hyps, "--out", opts.Out)
	report, err := os.ReadFile(opts.Out)
	if code != 0 || err != nil || !strings.Contains(string(report), `"corpus": "made-up_v9"`) {
		t.Fatalf("exit %d, report %s, %v; printed %s", code, report, err, printed)
	}
	for name, c := range map[string]struct {
		args []string
		code int
		says string
	}{
		"no hypotheses":     {args: []string{"--corpus", opts.Corpus}, code: 2, says: "usage:"},
		"a stray argument":  {args: []string{"--corpus", opts.Corpus, "--hyps", opts.Hyps, "stray"}, code: 2, says: "usage:"},
		"an unreadable one": {args: []string{"--corpus", opts.Corpus, "--hyps", opts.Hyps + ".absent"}, code: 1, says: ".absent"},
	} {
		if code, printed := runMain(t, c.args...); code != c.code || !strings.Contains(printed, c.says) {
			t.Errorf("%s: exit %d, printed %s", name, code, printed)
		}
	}
}

package journeys

import (
	"bytes"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/gateoutput"
)

// Schema names the form of result.json.
const Schema = "rightkit.journeys.go/3"

// The states of a journey and of a test. Only Passed is a pass. A journey has the first state of this list that one of its tests has.
const (
	Failed  = "failed"
	Blocked = "blocked" // the test's errors, or its skip, start with "BLOCKED:": it could not check the app
	Missing = "missing" // nothing ran: the entry names no Go test, or the program did not report on it
	Skipped = "skipped" // the test, or a part of it, skipped itself
	Passed  = "passed"
)

var worstFirst = []string{Failed, Blocked, Missing, Skipped, Passed}

// Outcome is what one journey did.
type Outcome struct {
	Expected      string        `json:"expected"`
	Actual        string        `json:"actual"`
	Surface       string        `json:"surface,omitempty"`
	Batch         string        `json:"batch,omitempty"`
	Tokens        []string      `json:"tokens,omitempty"`
	Reset         string        `json:"reset,omitempty"`
	ID            string        `json:"id"`
	Status        string        `json:"status"`
	Reason        string        `json:"reason,omitempty"`
	Program       string        `json:"program,omitempty"`
	ProgramSHA256 string        `json:"program_sha256,omitempty"`
	StartedAt     time.Time     `json:"started_at"`
	DurationMS    int64         `json:"duration_ms"`
	Tests         []TestOutcome `json:"tests,omitempty"`
	// AppBuild is matched when a managed session proved that Gate's app ran, different when another did, and not-checked otherwise.
	AppBuild string `json:"app_build,omitempty"`
}

// TestOutcome is what one test of a journey did.
type TestOutcome struct {
	Test       string `json:"test"`
	Status     string `json:"status"`
	Reason     string `json:"reason,omitempty"`
	DurationMS int64  `json:"duration_ms"`
	Log        string `json:"log,omitempty"`
	LogSHA256  string `json:"log_sha256,omitempty"`
}

// Result is result.json. Commit is the commit the gate built the programs from.
type Result struct {
	RunID          string      `json:"run_id"`
	Host           Host        `json:"host"`
	Tree           string      `json:"tree"`
	BuildDigest    string      `json:"build_digest,omitempty"`
	TestDigest     string      `json:"test_digest,omitempty"`
	RunnerSHA256   string      `json:"runner_sha256"`
	Toolchain      string      `json:"toolchain"`
	Excluded       []Exclusion `json:"not_selected,omitempty"`
	Programs       []Attempt   `json:"programs"`
	Schema         string      `json:"schema"`
	App            string      `json:"app"`
	Platform       string      `json:"platform"`
	Commit         string      `json:"commit"`
	ManifestSHA256 string      `json:"manifest_sha256"`
	StartedAt      time.Time   `json:"started_at"`
	EndedAt        time.Time   `json:"ended_at"`
	Verdict        string      `json:"verdict"`
	Journeys       []Outcome   `json:"journeys"`
}

const usage = `usage:
  qa-journeys check [--root DIR]
  qa-journeys run   [--root DIR] --commit SHA --stored FILE... --out NEWDIR [--id ID]... [--show-output]
  qa-journeys verify RESULT [--root DIR] --stored FILE...

FILE is the reply of "gate stored --commit SHA --to build --workspace ID" ("-" reads standard input). Give the test program's first,
then "--stored FILE" again for the app and for right-ctl, whose record may be of another repository or commit. Set the app's own switch
for journeys in the environment: without it they skip themselves, and a skipped journey is not a pass.
verify runs nothing. It prints the commit, tree, manifest and passed journeys of RESULT, a result.json in its own folder, only when that is
a finished pass of the clean checkout in DIR and of the programs in the records. Use it on the host of the run: it reads Gate's files.
--show-output prints what a program that did not pass said. It can hold private text: it goes to standard error, never into NEWDIR.`

type idList []string

func (l *idList) String() string     { return strings.Join(*l, ",") }
func (l *idList) Set(s string) error { *l = append(*l, s); return nil }

// Main is the command. run returns 0 when every chosen journey passed, 1 when one did not, 2 when nothing was run. verify returns 0 for
// a bound pass, 1 for anything else, 2 when it was called wrongly.
func Main(args []string, stdin io.Reader, stdout, stderr io.Writer) int {
	refuse := func(err error) int { fmt.Fprintln(stderr, "qa-journeys:", err); return 2 }
	if len(args) == 0 || !slices.Contains([]string{"check", "run", "verify"}, args[0]) {
		return refuse(errors.New(usage))
	}
	flags := flag.NewFlagSet(args[0], flag.ContinueOnError)
	flags.SetOutput(stderr)
	flags.Usage = func() { fmt.Fprintln(stderr, usage) }
	root := flags.String("root", ".", "")
	var commit, out string
	var showOutput bool
	var ids, stored idList
	rest, result := args[1:], ""
	if args[0] == "verify" {
		if len(rest) == 0 || strings.HasPrefix(rest[0], "-") {
			return refuse(errors.New("verify needs a result.json"))
		}
		result, rest = rest[0], rest[1:]
	}
	if args[0] != "check" {
		flags.Var(&stored, "stored", "")
	}
	if args[0] == "run" {
		flags.StringVar(&commit, "commit", "", "")
		flags.StringVar(&out, "out", "", "")
		flags.BoolVar(&showOutput, "show-output", false, "")
		flags.Var(&ids, "id", "")
	}
	if err := flags.Parse(rest); err != nil {
		return 2
	}
	if flags.NArg() > 0 {
		return refuse(fmt.Errorf("unexpected argument %q", flags.Arg(0)))
	}
	text, err := os.ReadFile(filepath.Join(*root, "journeys.toml"))
	if err != nil {
		return refuse(err)
	}
	m, err := ReadManifest(*root, string(text))
	if err != nil {
		return refuse(fmt.Errorf("journeys.toml: %w", err))
	}
	if args[0] == "check" {
		var inGo, declared, groups int
		for _, j := range m.Journeys {
			if j.Go != nil {
				inGo++
			} else if j.Declared {
				declared++
			} else if len(j.Members) != 0 {
				groups++
			} else {
				return refuse(fmt.Errorf("journey %s has no Go test", j.ID))
			}
		}
		fmt.Fprintf(stdout, "%d journeys: %d in Go, %d only declared, %d groups\n", len(m.Journeys), inGo, declared, groups)
		return 0
	}
	if args[0] == "run" && (commit == "" || out == "") || len(stored) == 0 {
		return refuse(errors.New("run needs --commit, --stored and --out; verify needs --stored"))
	}
	var picked []Journey
	if args[0] == "run" {
		if picked, err = m.Select(ids, Platform()); err != nil {
			return refuse(err)
		}
	}
	var records []gateoutput.Record
	for i, file := range stored {
		if file == "-" && slices.Contains(stored[:i], file) {
			return refuse(errors.New("standard input holds one record"))
		}
		record, err := readRecord(file, stdin)
		if err != nil {
			return refuse(err)
		}
		records = append(records, record)
	}
	if args[0] == "verify" {
		v, err := verify(*root, result, stored, text, records, m)
		if err != nil {
			fmt.Fprintln(stderr, "qa-journeys: no verified pass:", err)
			return 1
		}
		if err := printVerified(stdout, v); err != nil {
			return refuse(err)
		}
		return 0
	}
	var show io.Writer
	if showOutput {
		show = stderr
	}
	return execute(*root, stored, out, text, commit, records, m, picked, stdout, stderr, show)
}

func readRecord(file string, stdin io.Reader) (gateoutput.Record, error) {
	if file == "-" {
		return gateoutput.ParseRecord(stdin)
	}
	f, err := os.Open(file)
	if err != nil {
		return gateoutput.Record{}, err
	}
	defer f.Close()
	return gateoutput.ParseRecord(f)
}

func resolve(record gateoutput.Record, commit, output string) (gateoutput.Resolved, error) {
	if Platform() == "windows" {
		output += ".exe"
	}
	return gateoutput.Resolve(record, commit, output, func(p string) (io.ReadCloser, error) { return os.Open(p) })
}

var (
	// The test program puts each error message between two control bytes.
	errorText = regexp.MustCompile(`(?s)\x0f *\S+\.go:\d+: (.*?)\x0e`)
	// plainText is a message that is no error, as t.Skip writes it.
	plainText = regexp.MustCompile(`(?m)^ +\S+\.go:\d+: (.*)$`)
	saysSo    = regexp.MustCompile(`(?i)^blocked:`)
)

// blockedText is the message of a test that could not check the app, or "". It is strict, since a failure of the app or of the clean-up
// must not hide behind a block: the program ended as a failed test does, without a panic; only one part failed; and every error starts
// with "BLOCKED:". A skipped test is blocked when its last message starts so.
func blockedText(log []byte, test string, failed []string, runErr error) string {
	if len(failed) == 0 {
		said := plainText.FindAllSubmatch(log, -1)
		if runErr != nil || len(said) == 0 || !saysSo.Match(said[len(said)-1][1]) {
			return ""
		}
		return strings.TrimSpace(string(said[len(said)-1][1]))
	}
	var exit *exec.ExitError
	if !errors.As(runErr, &exit) || exit.ExitCode() != 1 || bytes.Contains(log, []byte("panic: ")) {
		return ""
	}
	// One failed part and the tests around it: each name is the start of the next.
	names := slices.Clone(failed)
	slices.SortFunc(names, func(a, b string) int { return len(a) - len(b) })
	if names[0] != test {
		return "" // the program ended before the test itself was reported
	}
	for i := 1; i < len(names); i++ {
		if !strings.HasPrefix(names[i], names[i-1]+"/") {
			return ""
		}
	}
	said := errorText.FindAllSubmatch(log, -1)
	for _, m := range said {
		// A begin mark inside a message: two tests wrote at once.
		if !saysSo.Match(m[1]) || bytes.IndexByte(m[1], 0x0f) >= 0 {
			return ""
		}
	}
	if len(said) == 0 {
		return ""
	}
	return strings.TrimSpace(string(said[0][1]))
}

var report = regexp.MustCompile(`\x16 *--- (PASS|FAIL|SKIP): (\S+) \(`)

// judge reads the program's report on test and its parts. A pass needs a clean exit and exactly one PASS of the test itself, with no part
// failed or skipped.
func judge(log []byte, test string, runErr error) (status, reason string) {
	passes := 0
	var failed, skipped []string
	for _, line := range report.FindAllSubmatch(log, -1) {
		name := string(line[2])
		if name != test && !strings.HasPrefix(name, test+"/") {
			continue
		}
		switch string(line[1]) {
		case "FAIL":
			failed = append(failed, name)
		case "SKIP":
			skipped = append(skipped, name)
		default:
			if name == test {
				passes++
			}
		}
	}
	if len(failed)+len(skipped) > 0 {
		if said := blockedText(log, test, failed, runErr); said != "" {
			return Blocked, said
		}
	}
	switch {
	case len(failed) > 0:
		return Failed, "failed: " + strings.Join(failed, ", ")
	case runErr != nil:
		return Failed, "the program did not end well: " + runErr.Error()
	case len(skipped) > 0:
		return Skipped, "skipped: " + strings.Join(skipped, ", ")
	case passes != 1:
		return Missing, fmt.Sprintf("the program reported %d passes of %s", passes, test)
	}
	return Passed, ""
}

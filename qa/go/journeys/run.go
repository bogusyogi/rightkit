package journeys

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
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
const Schema = "rightkit.journeys.go/1"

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
	ID            string        `json:"id"`
	Status        string        `json:"status"`
	Reason        string        `json:"reason,omitempty"`
	Program       string        `json:"program,omitempty"`
	ProgramSHA256 string        `json:"program_sha256,omitempty"`
	StartedAt     time.Time     `json:"started_at"`
	DurationMS    int64         `json:"duration_ms"`
	Tests         []TestOutcome `json:"tests,omitempty"`
}

// TestOutcome is what one test of a journey did.
type TestOutcome struct {
	Test      string `json:"test"`
	Status    string `json:"status"`
	Reason    string `json:"reason,omitempty"`
	Log       string `json:"log,omitempty"`
	LogSHA256 string `json:"log_sha256,omitempty"`
}

// Result is result.json. Commit is the commit the gate built the programs from.
type Result struct {
	Schema         string    `json:"schema"`
	App            string    `json:"app"`
	Platform       string    `json:"platform"`
	Commit         string    `json:"commit"`
	ManifestSHA256 string    `json:"manifest_sha256"`
	StartedAt      time.Time `json:"started_at"`
	EndedAt        time.Time `json:"ended_at"`
	Verdict        string    `json:"verdict"`
	Journeys       []Outcome `json:"journeys"`
}

const usage = `usage:
  qa-journeys check [--root DIR]
  qa-journeys run   [--root DIR] --commit SHA --stored FILE --out NEWDIR [--id ID]...

FILE is the reply of "gate stored --commit SHA --to build" for SHA ("-" reads standard input). Set the app's own switch
for journeys in the environment: without it they skip themselves, and a skipped journey is not a pass.`

type idList []string

func (l *idList) String() string     { return strings.Join(*l, ",") }
func (l *idList) Set(s string) error { *l = append(*l, s); return nil }

// Main is the command. It returns 0 when every chosen journey passed, 1 when one did not, 2 when nothing was run.
func Main(args []string, stdin io.Reader, stdout, stderr io.Writer) int {
	refuse := func(err error) int { fmt.Fprintln(stderr, "qa-journeys:", err); return 2 }
	if len(args) == 0 || args[0] != "check" && args[0] != "run" {
		return refuse(errors.New(usage))
	}
	flags := flag.NewFlagSet(args[0], flag.ContinueOnError)
	flags.SetOutput(stderr)
	flags.Usage = func() { fmt.Fprintln(stderr, usage) }
	root := flags.String("root", ".", "")
	var commit, stored, out string
	var ids idList
	if args[0] == "run" {
		flags.StringVar(&commit, "commit", "", "")
		flags.StringVar(&stored, "stored", "", "")
		flags.StringVar(&out, "out", "", "")
		flags.Var(&ids, "id", "")
	}
	if err := flags.Parse(args[1:]); err != nil {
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
		var inGo, declared int
		for _, j := range m.Journeys {
			if j.Go != nil {
				inGo++
			} else if j.Declared {
				declared++
			}
		}
		fmt.Fprintf(stdout, "%d journeys: %d in Go, %d only declared, %d without a Go test\n", len(m.Journeys), inGo, declared, len(m.Journeys)-inGo-declared)
		return 0
	}
	if commit == "" || stored == "" || out == "" {
		return refuse(errors.New("run needs --commit, --stored and --out"))
	}
	picked, err := m.Select(ids, Platform())
	if err != nil {
		return refuse(err)
	}
	record, err := readRecord(stored, stdin)
	if err != nil {
		return refuse(err)
	}
	// Every program is found before the first journey starts.
	programs := map[string]gateoutput.Resolved{}
	for _, j := range picked {
		if j.Go == nil {
			continue
		}
		if programs[j.ID], err = resolve(record, commit, j.Go.Output); err != nil {
			return refuse(fmt.Errorf("journey %s: %w", j.ID, err))
		}
	}
	if err := os.Mkdir(out, 0o700); err != nil {
		return refuse(err)
	}
	sum := sha256.Sum256(text)
	r := Result{Schema: Schema, App: m.App, Platform: Platform(), Commit: commit, ManifestSHA256: hex.EncodeToString(sum[:]), StartedAt: time.Now().UTC(), Verdict: Passed}
	for _, j := range picked {
		o := runJourney(*root, out, j, programs[j.ID])
		if o.Status != Passed {
			r.Verdict = Failed
		}
		fmt.Fprintln(stdout, strings.TrimSpace(fmt.Sprintf("%-8s %s  %s", o.Status, o.ID, o.Reason)))
		r.Journeys = append(r.Journeys, o)
	}
	r.EndedAt = time.Now().UTC()
	data, err := json.MarshalIndent(r, "", "  ")
	if err == nil {
		err = os.WriteFile(filepath.Join(out, "result.json"), append(data, '\n'), 0o600)
	}
	if err != nil {
		fmt.Fprintln(stderr, "qa-journeys: the result is not written:", err)
		return 1
	}
	if r.Verdict != Passed {
		return 1
	}
	return 0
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

// runJourney runs a journey's tests one after another, each in a program of its own. It waits without a limit: a journey stopped from
// outside could not put the owner's data back.
func runJourney(root, out string, j Journey, program gateoutput.Resolved) Outcome {
	o := Outcome{ID: j.ID, StartedAt: time.Now().UTC()}
	if j.Go == nil {
		o.Status, o.Reason = Missing, "the entry names no Go test"
		return o
	}
	o.Program, o.ProgramSHA256 = program.Workspace+"/"+program.Name, program.SHA256
	worst := len(worstFirst)
	for i, test := range j.Go.Tests {
		t := runTest(program.Path, filepath.Join(root, filepath.FromSlash(j.Go.Dir)), test, out, fmt.Sprintf("%s.%d.log", j.ID, i+1))
		if at := slices.Index(worstFirst, t.Status); at < worst {
			worst, o.Status, o.Reason = at, t.Status, t.Reason
		}
		o.Tests = append(o.Tests, t)
	}
	o.DurationMS = time.Since(o.StartedAt).Milliseconds()
	return o
}

func runTest(program, dir, test, out, logName string) TestOutcome {
	file := filepath.Join(out, logName)
	runErr := runProgram(program, dir, test, file)
	log, err := os.ReadFile(file)
	if err != nil {
		return TestOutcome{Test: test, Status: Failed, Reason: errors.Join(runErr, err).Error()}
	}
	sum := sha256.Sum256(log)
	t := TestOutcome{Test: test, Log: logName, LogSHA256: hex.EncodeToString(sum[:])}
	t.Status, t.Reason = judge(log, test, runErr)
	return t
}

func runProgram(program, dir, test, logFile string) error {
	log, err := os.OpenFile(logFile, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0o600)
	if err != nil {
		return err
	}
	// test2json marks the test program's own report lines with a control byte, so a line a journey prints is not taken for one.
	cmd := exec.Command(program, "-test.run=^"+test+"$", "-test.v=test2json", "-test.timeout=0", "-test.paniconexit0")
	cmd.Dir, cmd.Stdout, cmd.Stderr = dir, log, log
	return errors.Join(cmd.Run(), log.Close())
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

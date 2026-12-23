// Package xctest runs a set of XCUITest journeys through xcodebuild test-without-building and
// prints one verdict from the result bundle.
package xctest

import (
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"time"
)

const (
	xcrunPath   = "/usr/bin/xcrun"
	tailLimit   = 64 << 10
	waitDelay   = 30 * time.Second
	readTimeout = 5 * time.Minute
)

// Suite is the app's journeys and the words that name them.
type Suite struct {
	// Name starts every message and names the flag set.
	Name string
	// Project and Scheme are the flag defaults.
	Project, Scheme string
	// Target is the test target and class, as in "AppUITests/LiveJourney".
	Target string
	// ResultName is the result bundle's file name.
	ResultName string
	// TempPrefix names the output folder made when -out is not given.
	TempPrefix string
	Tests      []string
	// ApproveTest runs only with -approve.
	ApproveTest string
	// ApproveEffect says what ApproveTest does, as in "sends a real message".
	ApproveEffect string
	// TestHelp and ApproveHelp are the usage text of -test and -approve.
	TestHelp, ApproveHelp string
	// Env is added to xcodebuild; ApproveEnv only with -approve.
	Env, ApproveEnv []string
}

type config struct {
	project     string
	scheme      string
	destination string
	xctestrun   string
	out         string
	timeout     time.Duration
	approve     bool
	tests       []string
}

type listFlag []string

func (l *listFlag) String() string {
	return strings.Join(*l, ",")
}

func (l *listFlag) Set(value string) error {
	for _, part := range strings.Split(value, ",") {
		if name := strings.TrimSpace(part); name != "" {
			*l = append(*l, name)
		}
	}
	return nil
}

type tailBuffer struct {
	data []byte
}

func (t *tailBuffer) Write(p []byte) (int, error) {
	t.data = append(t.data, p...)
	if extra := len(t.data) - tailLimit; extra > 0 {
		n := copy(t.data, t.data[extra:])
		t.data = t.data[:n]
	}
	return len(p), nil
}

func (t *tailBuffer) String() string {
	return string(t.data)
}

type testVerdict struct {
	Name     string   `json:"name"`
	Result   string   `json:"result"`
	Failures []string `json:"failures"`
}

type verdict struct {
	OK             bool          `json:"ok"`
	XcodebuildExit int           `json:"xcodebuild_exit"`
	ResultBundle   string        `json:"result_bundle"`
	Tests          []testVerdict `json:"tests"`
	Missing        []string      `json:"missing"`
	OutputTail     *string       `json:"output_tail,omitempty"`
}

// Run returns the process exit code: 0 passed, 1 a test failed or is missing, 2 no verdict.
func (s Suite) Run(args []string, stdout, stderr io.Writer) int {
	if runtime.GOOS != "darwin" {
		fmt.Fprintf(stderr, "%s: runs only on macOS, this is %s\n", s.Name, runtime.GOOS)
		return 2
	}
	cfg, err := s.parseConfig(args, stderr)
	if err != nil {
		fmt.Fprintln(stderr, s.Name+":", err)
		return 2
	}
	if err := checkInputs(cfg); err != nil {
		fmt.Fprintln(stderr, s.Name+":", err)
		return 2
	}
	bundle, err := s.prepareBundle(cfg.out)
	if err != nil {
		fmt.Fprintln(stderr, s.Name+":", err)
		return 2
	}

	ctx, cancel := context.WithTimeout(context.Background(), cfg.timeout)
	defer cancel()
	tail := &tailBuffer{}
	code, err := s.runXcodebuild(ctx, cfg, bundle, tail)
	if err != nil {
		fmt.Fprintln(stderr, s.Name+":", err)
		return 2
	}

	readCtx, readCancel := context.WithTimeout(context.Background(), readTimeout)
	defer readCancel()
	cases, err := readResults(readCtx, bundle)
	if err != nil {
		fmt.Fprintf(tail, "\n%s: could not read result bundle: %v\n", s.Name, err)
	}

	v := buildVerdict(cfg.tests, code, bundle, byName(cases), tail.String())
	enc := json.NewEncoder(stdout)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", "  ")
	if err := enc.Encode(v); err != nil {
		fmt.Fprintln(stderr, s.Name+": write verdict:", err)
		return 2
	}
	if v.OK {
		return 0
	}
	return 1
}

func (s Suite) parseConfig(args []string, stderr io.Writer) (config, error) {
	var cfg config
	var requested listFlag
	flags := flag.NewFlagSet(s.Name, flag.ContinueOnError)
	flags.SetOutput(stderr)
	flags.StringVar(&cfg.project, "project", s.Project, "path to the .xcodeproj")
	flags.StringVar(&cfg.scheme, "scheme", s.Scheme, "scheme that owns the UI test target")
	flags.StringVar(&cfg.destination, "destination", "", "xcodebuild destination, e.g. platform=iOS,id=<udid> (required)")
	flags.StringVar(&cfg.xctestrun, "xctestrun", "", "optional .xctestrun file, used instead of -project and -scheme")
	flags.Var(&requested, "test", s.TestHelp)
	flags.BoolVar(&cfg.approve, "approve", false, s.ApproveHelp)
	flags.StringVar(&cfg.out, "out", "", "directory for the result bundle; default a new temp dir")
	flags.DurationVar(&cfg.timeout, "timeout", 30*time.Minute, "overall duration before xcodebuild is killed")
	if err := flags.Parse(args); err != nil {
		return cfg, err
	}
	if flags.NArg() > 0 {
		return cfg, fmt.Errorf("unexpected argument %q", flags.Arg(0))
	}
	if cfg.destination == "" {
		return cfg, errors.New("-destination is required")
	}
	if cfg.timeout <= 0 {
		return cfg, errors.New("-timeout must be positive")
	}
	tests, err := s.resolveTests(requested, cfg.approve)
	if err != nil {
		return cfg, err
	}
	cfg.tests = tests
	return cfg, nil
}

func (s Suite) resolveTests(requested []string, approve bool) ([]string, error) {
	names := append([]string{}, s.Tests...)
	if approve {
		names = append(names, s.ApproveTest)
	}
	if len(requested) == 0 {
		return names, nil
	}
	known := make(map[string]bool, len(names))
	for _, name := range names {
		known[name] = true
	}
	seen := make(map[string]bool, len(requested))
	var out []string
	for _, name := range requested {
		if !known[name] {
			if name == s.ApproveTest {
				return nil, fmt.Errorf("%s %s and runs only with -approve", s.ApproveTest, s.ApproveEffect)
			}
			return nil, fmt.Errorf("unknown test %q, want one of %s", name, strings.Join(names, ", "))
		}
		if seen[name] {
			continue
		}
		seen[name] = true
		out = append(out, name)
	}
	return out, nil
}

func checkInputs(cfg config) error {
	if cfg.xctestrun != "" {
		if _, err := os.Stat(cfg.xctestrun); err != nil {
			return fmt.Errorf("xctestrun file: %w", err)
		}
		return nil
	}
	if _, err := os.Stat(cfg.project); err != nil {
		return fmt.Errorf("project: %w", err)
	}
	return nil
}

func (s Suite) prepareBundle(out string) (string, error) {
	dir := out
	if dir == "" {
		tmp, err := os.MkdirTemp("", s.TempPrefix)
		if err != nil {
			return "", fmt.Errorf("create temp out dir: %w", err)
		}
		dir = tmp
	}
	dir, err := filepath.Abs(dir)
	if err != nil {
		return "", fmt.Errorf("resolve out dir: %w", err)
	}
	bundle := filepath.Join(dir, s.ResultName)
	if _, err := os.Lstat(bundle); err == nil {
		return "", fmt.Errorf("result bundle already exists, refusing to overwrite: %s", bundle)
	} else if !errors.Is(err, fs.ErrNotExist) {
		return "", fmt.Errorf("check result bundle path: %w", err)
	}
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return "", fmt.Errorf("create out dir: %w", err)
	}
	return bundle, nil
}

func (s Suite) xcodebuildArgs(cfg config, bundle string) []string {
	args := []string{"xcodebuild", "test-without-building"}
	if cfg.xctestrun != "" {
		args = append(args, "-xctestrun", cfg.xctestrun)
	} else {
		args = append(args, "-project", cfg.project, "-scheme", cfg.scheme)
	}
	args = append(args, "-destination", cfg.destination, "-resultBundlePath", bundle)
	for _, name := range cfg.tests {
		args = append(args, "-only-testing:"+s.Target+"/"+name)
	}
	return args
}

func (s Suite) runXcodebuild(ctx context.Context, cfg config, bundle string, tail io.Writer) (int, error) {
	cmd := exec.CommandContext(ctx, xcrunPath, s.xcodebuildArgs(cfg, bundle)...)
	cmd.Env = append(os.Environ(), s.Env...)
	if cfg.approve {
		cmd.Env = append(cmd.Env, s.ApproveEnv...)
	}
	cmd.Stdout = tail
	cmd.Stderr = tail
	cmd.WaitDelay = waitDelay
	runErr := cmd.Run()
	var exitErr *exec.ExitError
	switch {
	case errors.Is(ctx.Err(), context.DeadlineExceeded):
		fmt.Fprintf(tail, "\n%s: xcodebuild killed after the %s timeout\n", s.Name, cfg.timeout)
		return -1, nil
	case runErr == nil, errors.Is(runErr, exec.ErrWaitDelay):
		return cmd.ProcessState.ExitCode(), nil
	case errors.As(runErr, &exitErr):
		return exitErr.ExitCode(), nil
	default:
		return 0, fmt.Errorf("start xcodebuild: %w", runErr)
	}
}

func buildVerdict(tests []string, code int, bundle string, cases map[string]caseResult, tail string) verdict {
	v := verdict{XcodebuildExit: code, ResultBundle: bundle, Tests: []testVerdict{}, Missing: []string{}}
	allPassed := true
	for _, name := range tests {
		c, found := cases[name]
		if !found {
			v.Missing = append(v.Missing, name)
			v.Tests = append(v.Tests, testVerdict{Name: name, Result: "NotFound", Failures: []string{}})
			allPassed = false
			continue
		}
		if c.result != passed {
			allPassed = false
		}
		failures := c.failures
		if failures == nil {
			failures = []string{}
		}
		v.Tests = append(v.Tests, testVerdict{Name: name, Result: c.result, Failures: failures})
	}
	v.OK = code == 0 && allPassed
	if !v.OK {
		v.OutputTail = &tail
	}
	return v
}

package conformance

import (
	"encoding/json"
	"fmt"
	"os"
	"regexp"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/ax/internal/artifact"
	"github.com/bogusyogi/rightkit/ax/internal/childenv"
	"github.com/bogusyogi/rightkit/ax/internal/manifest"
	"github.com/bogusyogi/rightkit/ax/internal/mcp"
	"github.com/bogusyogi/rightkit/ax/internal/proc"
	"github.com/bogusyogi/rightkit/ax/internal/redact"
	"github.com/bogusyogi/rightkit/ax/internal/verdict"
)

// The CLI profile checks what an agent meets first when it drives a program
// it has never seen: it asks for help, asks for the version, and gets
// something wrong. Each check is one run of the shipped program in an empty
// working directory with an isolated environment. Only invocations that
// cannot do work are made unasked (--help, --version, an option that does not
// exist); anything else runs only when the manifest lists it.

const (
	unknownOption     = "--right-ax-unknown-option"
	unknownCommand    = "right-ax-unknown-command"
	defaultCLITimeout = 15 * time.Second
)

// CLICheck is one run of the program and what it showed.
type CLICheck struct {
	ID         string   `json:"id"`
	Status     string   `json:"status"`
	Args       []string `json:"args"`
	ExitCode   *int     `json:"exitCode"`
	Detail     string   `json:"detail"`
	Sample     string   `json:"sample,omitempty"`
	DurationMs int64    `json:"durationMs"`
}

// CLIProgram is the bound program.
type CLIProgram struct {
	Command string   `json:"command"`
	Args    []string `json:"args"`
}

// CLIReport is the CLI profile's result.
type CLIReport struct {
	Artifact *artifact.Artifact `json:"artifact"`
	Program  *CLIProgram        `json:"program"`
	Checks   []CLICheck         `json:"checks"`
	Totals   map[string]int     `json:"totals"`
	Fatal    *verdict.Fatal     `json:"fatal"`
	Unproven []string           `json:"unproven"`
	Verdict  verdict.Verdict    `json:"verdict"`
}

var (
	ansiEscape    = regexp.MustCompile("\x1b\\[[0-9;?]*[A-Za-z]")
	versionNumber = regexp.MustCompile(`\d+\.\d+(?:\.\d+)?`)
)

type cliRunner struct {
	program CLIProgram
	surface *manifest.CLI
	timeout time.Duration
}

type cliRun struct {
	outcome proc.Outcome
	stdout  string
	stderr  string
	problem string // set when the run itself could not be judged
}

func (r *cliRunner) run(extra []string) (cliRun, []string) {
	args := append(append([]string{}, r.program.Args...), extra...)
	isolation, err := childenv.New(r.surface.PassEnv)
	if err != nil {
		return cliRun{problem: "could not prepare an isolated environment: " + err.Error()}, args
	}
	defer isolation.Cleanup()
	workdir, err := os.MkdirTemp("", "right-ax-cli-")
	if err != nil {
		return cliRun{problem: "could not create a working directory: " + err.Error()}, args
	}
	defer os.RemoveAll(workdir)
	outcome := proc.Run(proc.RunOptions{Command: r.program.Command, Args: args, Dir: workdir, Env: isolation.Env, Timeout: r.timeout})
	run := cliRun{outcome: outcome, stdout: string(outcome.Stdout), stderr: string(outcome.Stderr)}
	switch {
	case outcome.StartError != nil:
		run.problem = "the program could not be started: " + redact.Text(outcome.StartError.Error())
	case outcome.TimedOut:
		run.problem = fmt.Sprintf("the program did not end within %dms", r.timeout.Milliseconds())
	case outcome.OutputTooLarge != "":
		run.problem = "the program wrote more than 1 MiB to " + outcome.OutputTooLarge
	case outcome.Signal != "":
		run.problem = "the program was ended by signal " + outcome.Signal
	}
	return run, args
}

func sample(text string) string {
	text = strings.TrimSpace(text)
	runes := []rune(text)
	if len(runes) > 300 {
		text = string(runes[:300])
	}
	return redact.Text(text)
}

// judge fills a check from one run. wantZero says which exit status is right.
func judge(id string, args []string, run cliRun, wantZero bool, extra func(cliRun) string) CLICheck {
	check := CLICheck{ID: id, Args: args, DurationMs: run.outcome.DurationRounded.Milliseconds(), Status: StatusFail}
	if run.problem != "" {
		check.Detail = run.problem
		return check
	}
	code := run.outcome.ExitCode
	check.ExitCode = &code
	if hits := mcp.FindStackTraces(run.stdout + "\n" + run.stderr); len(hits) > 0 {
		check.Detail = "raw stack trace in output"
		check.Sample = redact.Text(hits[0].Text)
		return check
	}
	if wantZero && code != 0 {
		check.Detail = fmt.Sprintf("exited %d, expected 0", code)
		check.Sample = sample(run.stderr)
		return check
	}
	if !wantZero && code == 0 {
		check.Detail = "exited 0 for input it should refuse"
		check.Sample = sample(run.stdout)
		return check
	}
	if problem := extra(run); problem != "" {
		check.Detail = problem
		return check
	}
	check.Status = StatusPass
	check.Detail = fmt.Sprintf("exited %d", code)
	return check
}

func helpText(run cliRun) string {
	if strings.TrimSpace(run.stdout) == "" {
		return "printed no help on stdout"
	}
	if ansiEscape.MatchString(run.stdout) {
		return "help on a pipe contains terminal escape codes"
	}
	return ""
}

func refusalText(run cliRun) string {
	if strings.TrimSpace(run.stderr) == "" {
		return "refused the input without saying why on stderr"
	}
	return ""
}

// RunCLI checks the manifest's command-line program from the artifact.
func RunCLI(m *manifest.Manifest, bound *artifact.Artifact) *CLIReport {
	report := &CLIReport{Artifact: bound, Checks: []CLICheck{}, Totals: map[string]int{StatusPass: 0, StatusFail: 0}, Unproven: []string{}, Verdict: verdict.Fail}
	surface := m.Surfaces.CLI
	command, err := bound.Bind("CLI", surface.Command, surface.Args, artifact.Token)
	if err != nil {
		report.Fatal = &verdict.Fatal{Code: "invalid_artifact", Message: redact.Text(err.Error())}
		return report
	}
	report.Program = &CLIProgram{Command: command.Command, Args: command.Args}
	runner := &cliRunner{program: *report.Program, surface: surface, timeout: defaultCLITimeout}
	if surface.TimeoutMs > 0 {
		runner.timeout = time.Duration(surface.TimeoutMs) * time.Millisecond
	}
	add := func(id string, extra []string, wantZero bool, check func(cliRun) string) {
		run, args := runner.run(extra)
		report.Checks = append(report.Checks, judge(id, args, run, wantZero, check))
	}

	add("help", []string{"--help"}, true, helpText)
	add("version", []string{"--version"}, true, func(run cliRun) string {
		if !versionNumber.MatchString(run.stdout) {
			return "printed no version number on stdout"
		}
		return ""
	})
	add("unknown-option", []string{unknownOption}, false, refusalText)

	if surface.Commands == nil {
		report.Unproven = append(report.Unproven, "surfaces.cli.commands is not declared, so no subcommand was inspected; list them, or declare an empty list for a program that has none")
	}
	if len(surface.Commands) > 0 {
		// Only a program with subcommands is sure to treat a bare word as a
		// command name and not as work to do.
		add("unknown-command", []string{unknownCommand}, false, refusalText)
	}
	for _, declared := range surface.Commands {
		label := strings.Join(declared.Args, " ")
		add("command-help: "+label, append(append([]string{}, declared.Args...), "--help"), true, helpText)
		if declared.JSON {
			add("command-json: "+label, declared.Args, true, func(run cliRun) string {
				var parsed any
				if err := json.Unmarshal([]byte(run.stdout), &parsed); err != nil {
					return "stdout is not one JSON value: " + err.Error()
				}
				return ""
			})
		}
	}

	for _, check := range report.Checks {
		report.Totals[check.Status]++
	}
	switch {
	case report.Totals[StatusFail] > 0:
		report.Verdict = verdict.Fail
	case len(report.Unproven) > 0:
		report.Verdict = verdict.Unproven
	default:
		report.Verdict = verdict.Pass
	}
	return report
}

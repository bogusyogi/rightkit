// Command rightkit-qa-ios runs the iOS QA tools with an app's values from a config file.
package main

import (
	"errors"
	"fmt"
	"io"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/ios"
)

const usage = `rightkit-qa-ios <command> --config <file>

  shortcut-e2e --device <id> --output <new dir> [--cold] [--entry shortcut-url|action-button] [--native-driver <file>] [--duration <2-15>]
  trace-summary <trace.jsonl> [--after-event-index <n>] [--max-age-minutes <n>] [--max-transcription-total-ms <n>]
                [--min-transcription-chars <n>] [--require-local-model-engine] [--require <surface>]... [--report-md <file>]
  shortcut-build [--output <file>]

The config file holds the app's values: shortcutE2e, traceSummary and shortcut { output, ...spec }.`

type usageError string

func (e usageError) Error() string { return string(e) }

var (
	booleanOptions = []string{"help", "cold", "require-local-model-engine"}
	textOptions    = []string{"config", "device", "output", "entry", "native-driver", "duration", "after-event-index",
		"max-age-minutes", "max-transcription-total-ms", "min-transcription-chars", "require", "report-md"}
	decimal = regexp.MustCompile(`^[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?$`)
)

type arguments struct {
	values      map[string][]string
	positionals []string
}

func (a arguments) has(name string) bool { return len(a.values[name]) > 0 }

// last returns the last value given for an option, or "".
func (a arguments) last(name string) string {
	if values := a.values[name]; len(values) > 0 {
		return values[len(values)-1]
	}
	return ""
}

func parseArguments(argv []string) (arguments, error) {
	a := arguments{values: map[string][]string{}}
	for i := 0; i < len(argv); i++ {
		arg := argv[i]
		if arg == "--" {
			a.positionals = append(a.positionals, argv[i+1:]...)
			break
		}
		if arg == "-h" {
			arg = "--help"
		}
		if len(arg) < 2 || arg[0] != '-' {
			a.positionals = append(a.positionals, arg)
			continue
		}
		name, value, inline := strings.Cut(strings.TrimPrefix(arg, "--"), "=")
		long := strings.HasPrefix(arg, "--")
		switch {
		case long && slices.Contains(booleanOptions, name):
			if inline {
				shown := "--" + name
				if name == "help" {
					shown = "-h, --help"
				}
				return a, usageError("Option '" + shown + "' does not take an argument")
			}
			a.values[name] = append(a.values[name], "true")
		case long && slices.Contains(textOptions, name):
			if !inline {
				if i+1 >= len(argv) {
					return a, usageError("Option '--" + name + " <value>' argument missing")
				}
				i++
				value = argv[i]
				if len(value) > 1 && value[0] == '-' {
					return a, usageError("Option '--" + name + "' argument is ambiguous.\nDid you forget to specify the option argument for '--" + name + "'?\nTo specify an option argument starting with a dash use '--" + name + "=-XYZ'.")
				}
			}
			a.values[name] = append(a.values[name], value)
		default:
			shown, _, _ := strings.Cut(arg, "=")
			return a, usageError("Unknown option '" + shown + "'. To specify a positional argument starting with a '-', place it at the end of the command after '--', as in '-- \"" + shown + "\"")
		}
	}
	return a, nil
}

// number is nil when the option is absent. It accepts what JavaScript's Number accepts, finite only.
func (a arguments) number(name string, integer bool) (*float64, error) {
	if !a.has(name) {
		return nil, nil
	}
	text := strings.TrimSpace(a.last(name))
	value, ok := 0.0, false
	if len(text) > 2 && text[0] == '0' && strings.ContainsRune("xXoObB", rune(text[1])) {
		if n, err := strconv.ParseUint(text, 0, 64); err == nil && !strings.Contains(text, "_") {
			value, ok = float64(n), true
		}
	} else if decimal.MatchString(text) {
		n, err := strconv.ParseFloat(text, 64)
		value, ok = n, err == nil
	}
	if !ok || (integer && value != math.Trunc(value)) {
		kind := "a number"
		if integer {
			kind = "an integer"
		}
		return nil, usageError("--" + name + " must be " + kind)
	}
	return &value, nil
}

func insideRepository(folder, declared string) (string, error) {
	top, err := exec.Command("git", "-C", folder, "rev-parse", "--show-toplevel").Output()
	if err != nil {
		return "", usageError("the config must be in a git repository")
	}
	resolve := func(base string) string {
		if filepath.IsAbs(declared) {
			return filepath.Clean(declared)
		}
		return filepath.Join(base, declared)
	}
	realTop, err := filepath.EvalSymlinks(strings.TrimSpace(string(top)))
	if err != nil {
		return "", err
	}
	realFolder, err := filepath.EvalSymlinks(folder)
	if err != nil {
		return "", err
	}
	fromTop, err := filepath.Rel(realTop, resolve(realFolder))
	if err != nil || fromTop == ".." || strings.HasPrefix(fromTop, ".."+string(filepath.Separator)) {
		return "", usageError("shortcut.output " + declared + " leaves the git repository")
	}
	return resolve(folder), nil
}

func dispatch(argv []string, stdout, stderr io.Writer) (int, error) {
	a, err := parseArguments(argv)
	if err != nil {
		return 0, err
	}
	if a.has("help") {
		fmt.Fprintln(stdout, usage)
		return 0, nil
	}
	command, trace := "(none)", ""
	if len(a.positionals) > 0 {
		command = a.positionals[0]
	}
	if len(a.positionals) > 1 {
		trace = a.positionals[1]
	}
	configPath := a.last("config")
	if configPath == "" {
		return 0, usageError("--config is required")
	}
	data, err := os.ReadFile(configPath)
	if err != nil {
		return 0, err
	}
	parsed, err := ios.ParseJSON(data)
	if err != nil {
		return 0, err
	}
	config, _ := parsed.(*ios.Object)
	section := func(name string) (any, error) {
		value := config.Get(name)
		if !ios.Truthy(value) {
			return nil, usageError(configPath + " has no " + name + " section")
		}
		return value, nil
	}

	switch command {
	case "shortcut-e2e":
		entry := "shortcut-url"
		if a.has("entry") {
			entry = a.last("entry")
		}
		options := ios.ShortcutE2EOptions{Device: a.last("device"), Output: a.last("output"), Cold: a.has("cold"),
			Entry: entry, NativeDriver: a.last("native-driver"), Duration: 4}
		duration, err := a.number("duration", false)
		if err != nil {
			return 0, err
		}
		if duration != nil {
			options.Duration = *duration
		}
		if options.Device == "" || options.Output == "" {
			return 0, usageError("--device and --output are required")
		}
		if entry != "shortcut-url" && entry != "action-button" {
			return 0, usageError("--entry must be shortcut-url or action-button")
		}
		if options.Duration < 2 || options.Duration > 15 {
			return 0, usageError("Capture duration must be 2–15 seconds")
		}
		if entry == "action-button" {
			info, err := os.Stat(options.NativeDriver)
			if err != nil || !info.Mode().IsRegular() {
				return 0, usageError("Action Button requires existing authenticated --native-driver")
			}
		}
		value, err := section("shortcutE2e")
		if err != nil {
			return 0, err
		}
		run, err := ios.ParseShortcutE2EConfig(value)
		if err != nil {
			return 0, err
		}
		passed, err := ios.RunShortcutE2E(run, options, stdout)
		if err != nil {
			return 0, err
		}
		if !passed {
			return 1, nil
		}
		return 0, nil

	case "trace-summary":
		if trace == "" {
			return 0, usageError("trace-summary needs a trace file")
		}
		value, err := section("traceSummary")
		if err != nil {
			return 0, err
		}
		gates := ios.TraceGates{RequireLocalModelEngine: a.has("require-local-model-engine"),
			Require: a.values["require"], ReportMD: a.last("report-md")}
		for _, gate := range []struct {
			name    string
			integer bool
			into    **float64
		}{
			{"after-event-index", true, &gates.AfterEventIndex},
			{"max-age-minutes", false, &gates.MaxAgeMinutes},
			{"max-transcription-total-ms", true, &gates.MaxTranscriptionTotalMs},
			{"min-transcription-chars", true, &gates.MinTranscriptionChars},
		} {
			if *gate.into, err = a.number(gate.name, gate.integer); err != nil {
				return 0, err
			}
		}
		summary, err := ios.ParseTraceSummaryConfig(value)
		if err != nil {
			return 0, err
		}
		return ios.SummarizeTrace(trace, summary, gates, stdout, stderr, time.Now())

	case "shortcut-build":
		value, err := section("shortcut")
		if err != nil {
			return 0, err
		}
		output := a.last("output")
		if !a.has("output") {
			spec, _ := value.(*ios.Object)
			declared, ok := spec.Get("output").(string)
			if !ok {
				return 0, errors.New("shortcut.output must be a string")
			}
			absolute, err := filepath.Abs(configPath)
			if err != nil {
				return 0, err
			}
			if output, err = insideRepository(filepath.Dir(absolute), declared); err != nil {
				return 0, err
			}
		}
		if err := ios.BuildShortcut(value, output); err != nil {
			return 0, err
		}
		fmt.Fprintln(stdout, output)
		return 0, nil
	}
	return 0, usageError("unknown command: " + command)
}

// run returns the exit code: 0 pass, 1 a failure, 2 wrong usage or unusable input.
func run(argv []string, stdout, stderr io.Writer) int {
	code, err := dispatch(argv, stdout, stderr)
	if err == nil {
		return code
	}
	var wrong usageError
	if errors.As(err, &wrong) {
		fmt.Fprintf(stderr, "%s\n\n%s\n", wrong, usage)
		return 2
	}
	fmt.Fprintln(stderr, err)
	return 1
}

func main() {
	os.Exit(run(os.Args[1:], os.Stdout, os.Stderr))
}

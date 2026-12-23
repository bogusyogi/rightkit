// Package cli is the right-ax command line: a table of commands, each with
// the positionals and options it accepts, routed into the packages that do
// the work.
//
// Before any command runs: --help or -h anywhere after the command prints
// that command's usage and exits 0; an undeclared option, a stray positional
// or a target starting with "-" exits 2; nothing touches the filesystem on a
// parse failure.
//
// Exit codes: 0 pass, 1 fail, 2 usage, 3 unproven (nothing failed, and the
// gate could not establish a pass).
package cli

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strconv"
	"strings"

	"github.com/bogusyogi/rightkit/ax/internal/adopt"
	"github.com/bogusyogi/rightkit/ax/internal/adversarial"
	"github.com/bogusyogi/rightkit/ax/internal/behavioral"
	"github.com/bogusyogi/rightkit/ax/internal/conformance"
	"github.com/bogusyogi/rightkit/ax/internal/manifest"
	"github.com/bogusyogi/rightkit/ax/internal/marketplace"
	"github.com/bogusyogi/rightkit/ax/internal/ownership"
	"github.com/bogusyogi/rightkit/ax/internal/plugin"
	"github.com/bogusyogi/rightkit/ax/internal/report"
	"github.com/bogusyogi/rightkit/ax/internal/static"
	"github.com/bogusyogi/rightkit/ax/internal/verdict"
	"github.com/bogusyogi/rightkit/ax/internal/version"
)

const (
	targetRequired = "required" // exactly one target
	targetOptional = "optional" // zero or one, default "."
	targetNone     = "none"
)

type command struct {
	usage  string
	target string   // "" for a group entry, which carries usage only
	values []string // options that take the next token as their value
	bools  []string // options that take no value
	repeat []string // value options that may be given more than once
}

var commands = map[string]command{
	"plugin": {usage: "right-ax plugin init <repo-path> [options] | right-ax plugin validate <repo-path>"},
	"plugin init": {
		usage: strings.Join([]string{
			"right-ax plugin init <repo-path> [--name] [--version] [--description] [--license] [--homepage] [--mcp-command] [--skill-name] [--force]",
			"              [--cli <program> --skill-description <text> [--commands a,b] [--hook-args \"<subcommand>\" [--hook-events E1,E2]]]",
			"  <repo-path> is required and is created when missing. An existing plugin.json is refused unless --force is given.",
		}, "\n"),
		target: targetRequired,
		values: []string{"name", "version", "description", "license", "homepage", "mcp-command", "skill-name", "cli", "skill-description", "commands", "hook-args", "hook-events"},
		bools:  []string{"force"},
	},
	"plugin validate": {usage: "right-ax plugin validate <repo-path>", target: targetOptional},
	"marketplace":     {usage: "right-ax marketplace build [--sources ...] [--out <dir>] [--check] | right-ax marketplace validate [--sources ...] [--out <dir>] (--workspace <dir> | --fetch) [--no-drift]"},
	"marketplace build": {
		usage: "right-ax marketplace build [--sources marketplace/plugins.json] [--out .] [--check]", target: targetNone,
		values: []string{"sources", "out"}, bools: []string{"check"},
	},
	"marketplace validate": {
		usage: "right-ax marketplace validate [--sources marketplace/plugins.json] [--out .] (--workspace <dir of checkouts, or the marketplace repository root> | --fetch) [--no-drift]", target: targetNone,
		values: []string{"sources", "out", "workspace"}, bools: []string{"fetch", "no-drift"},
	},
	"ax":             {usage: "right-ax ax <static|conformance|behavioral|adversarial|report> <repo-path> [--artifact-root <dir>]"},
	"ax static":      {usage: "right-ax ax static <repo-path> [--artifact-root <dir>]", target: targetOptional, values: []string{"artifact-root"}},
	"ax conformance": {usage: "right-ax ax conformance <repo-path> --artifact-root <dir> [--profile mcp|cli|all]", target: targetOptional, values: []string{"artifact-root", "profile"}},
	"ax behavioral":  {usage: "right-ax ax behavioral <repo-path> [--matrix --artifact-root <dir>] [--k <n>]", target: targetOptional, values: []string{"artifact-root", "k"}, bools: []string{"matrix"}},
	"ax adversarial": {usage: "right-ax ax adversarial <repo-path> --artifact-root <dir>", target: targetOptional, values: []string{"artifact-root"}},
	"ax report":      {usage: "right-ax ax report <repo-path> [--artifact-root <dir>] [--format json|sarif|markdown] [--k <n>]", target: targetOptional, values: []string{"artifact-root", "format", "k"}},
	"adopt": {
		usage: "right-ax adopt <repo-path> [--scenarios-dir <dir>] [--serve <program> [--serve-arg <argv>]...] [--dry-run]", target: targetOptional,
		values: []string{"scenarios-dir", "serve", "serve-arg"}, bools: []string{"dry-run"}, repeat: []string{"serve-arg"},
	},
	"ownership-review":         {usage: "right-ax ownership-review prepare <repo-path> --base <commit> --head <commit> [--out <file>] | right-ax ownership-review verify --packet <file> --receipt <file>"},
	"ownership-review prepare": {usage: "right-ax ownership-review prepare <repo-path> --base <commit> --head <commit> [--out <file>]", target: targetOptional, values: []string{"base", "head", "out"}},
	"ownership-review verify":  {usage: "right-ax ownership-review verify --packet <file> --receipt <file>", target: targetNone, values: []string{"packet", "receipt"}},
}

const help = `right-ax <command> [options]

Commands:
  plugin init <repo-path> [--name] [--version] [--description] [--license] [--homepage] [--mcp-command] [--skill-name] [--force]
              [--cli <program> --skill-description <text> [--commands a,b] [--hook-args "<subcommand>" [--hook-events E1,E2]]]
                                              Scaffold plugin.json, skills/<name>/SKILL.md and, when asked, mcp.json and hooks.
                                              The target directory is required and is created when missing.
                                              An existing plugin.json is refused unless --force is given.
  plugin validate <repo-path>                Validate layout, path safety, hooks, and the skill description gate
  marketplace build [--sources marketplace/plugins.json] [--out .] [--check]
                                              Generate the suite marketplace manifest(s) from the source list
  marketplace validate [--sources ...] [--out .] (--workspace <dir> | --fetch) [--no-drift]
                                              Source list valid, manifests in sync, every plugin resolves and validates
  ax static <repo-path> [--artifact-root <dir>]
                                              Contract checklist over the declared surface; no tool is called
  ax conformance <repo-path> --artifact-root <dir> [--profile mcp|cli|all]
                                              Run the shipped MCP server and CLI and check how they behave
  ax behavioral <repo-path> [--matrix --artifact-root <dir>] [--k <n>]
                                              Scenarios: the scripted stub, or real agents with --matrix
  ax adversarial <repo-path> --artifact-root <dir>
                                              The product's declared hostile cases against its MCP server
  ax report <repo-path> [--artifact-root <dir>] [--format json|sarif|markdown] [--k <n>]
                                              Every configured gate in one scorecard; gates and reports, never signs off
  adopt <repo-path> [--scenarios-dir <dir>] [--serve <program> [--serve-arg <argv>]...] [--dry-run]
                                              Infer and write .rightax.json for an existing repository
  ownership-review prepare <repo-path> --base <commit> --head <commit> [--out <file>]
                                              Prepare a bounded advisory review packet
  ownership-review verify --packet <file> --receipt <file>
                                              Validate a supervised receipt; findings remain advisory

Exit codes: 0 pass, 1 fail, 2 usage, 3 unproven (nothing failed, and a pass could not be established).
An artifact root is a directory outside the source repository that holds what a user receives.
`

type usageError struct {
	key     string
	message string
}

func (e *usageError) Error() string { return e.message }

func contains(list []string, want string) bool {
	for _, item := range list {
		if item == want {
			return true
		}
	}
	return false
}

type parsed struct {
	target   string
	hasValue map[string]bool
	values   map[string][]string
	bools    map[string]bool
}

func (p parsed) opt(name, fallback string) string {
	if list := p.values[name]; len(list) > 0 {
		return list[len(list)-1]
	}
	return fallback
}

func parseOptions(key string, tokens []string) (parsed, error) {
	spec := commands[key]
	out := parsed{hasValue: map[string]bool{}, values: map[string][]string{}, bools: map[string]bool{}}
	var positionals []string
	for index := 0; index < len(tokens); index++ {
		token := tokens[index]
		if !strings.HasPrefix(token, "-") {
			positionals = append(positionals, token)
			continue
		}
		name, long := strings.CutPrefix(token, "--")
		if long && contains(spec.values, name) {
			if index+1 >= len(tokens) {
				return out, &usageError{key, fmt.Sprintf("%s: --%s requires a value", key, name)}
			}
			index++
			if out.hasValue[name] && !contains(spec.repeat, name) {
				return out, &usageError{key, fmt.Sprintf("%s: --%s given more than once", key, name)}
			}
			out.hasValue[name] = true
			out.values[name] = append(out.values[name], tokens[index])
			continue
		}
		if long && contains(spec.bools, name) {
			out.bools[name] = true
			continue
		}
		hint := ""
		if len(positionals) == 0 && spec.target != targetNone {
			hint = " (a target path that starts with - is refused)"
		}
		return out, &usageError{key, fmt.Sprintf("%s: unknown option %s%s", key, token, hint)}
	}
	switch {
	case spec.target == targetNone && len(positionals) > 0:
		return out, &usageError{key, fmt.Sprintf("%s: unexpected argument %s", key, positionals[0])}
	case len(positionals) > 1:
		return out, &usageError{key, fmt.Sprintf("%s: expected one target path, got %d", key, len(positionals))}
	case spec.target == targetRequired && len(positionals) == 0:
		return out, &usageError{key, fmt.Sprintf("%s: requires an explicit target directory, for example: right-ax %s ./my-app", key, key)}
	case len(positionals) == 1 && positionals[0] == "":
		return out, &usageError{key, key + ": target directory must not be empty"}
	}
	if len(positionals) == 1 {
		out.target = positionals[0]
	}
	return out, nil
}

type app struct {
	stdout io.Writer
	stderr io.Writer
}

func (a *app) printJSON(value any) {
	encoder := json.NewEncoder(a.stdout)
	encoder.SetEscapeHTML(false)
	encoder.SetIndent("", "  ")
	if err := encoder.Encode(value); err != nil {
		fmt.Fprintf(a.stderr, "right-ax: could not encode the result: %v\n", err)
	}
}

func (a *app) usage(key, message string) int {
	fmt.Fprintf(a.stderr, "right-ax: %s\n", message)
	if spec, ok := commands[key]; ok {
		fmt.Fprintf(a.stderr, "usage: %s\n", spec.usage)
	}
	return verdict.ExitUsage
}

func absolute(path string) string {
	if path == "" {
		path = "."
	}
	resolved, err := filepath.Abs(path)
	if err != nil {
		return path
	}
	return resolved
}

func list(text string) []string {
	out := []string{}
	for _, item := range strings.Split(text, ",") {
		if item = strings.TrimSpace(item); item != "" {
			out = append(out, item)
		}
	}
	return out
}

// Run runs right-ax with the given arguments (without the program name) and
// returns its exit code.
func Run(args []string, stdout, stderr io.Writer) int {
	a := &app{stdout: stdout, stderr: stderr}
	if len(args) == 0 || args[0] == "-h" || args[0] == "--help" {
		fmt.Fprint(stdout, help)
		return 0
	}
	if args[0] == "--version" || args[0] == "-v" {
		fmt.Fprintf(stdout, "right-ax %s\n", version.Version)
		return 0
	}
	first, second := args[0], ""
	if len(args) > 1 {
		second = args[1]
	}
	key := first
	tokens := args[1:]
	if _, ok := commands[first+" "+second]; ok {
		key = first + " " + second
		tokens = args[2:]
	}
	spec, known := commands[key]
	if !known {
		fmt.Fprintf(stderr, "right-ax: unknown command: %s\n\n%s", first, help)
		return verdict.ExitUsage
	}
	for _, token := range args[1:] {
		if token == "--help" || token == "-h" {
			fmt.Fprintf(stdout, "usage: %s\n\nRun `right-ax --help` for every command.\n", spec.usage)
			return 0
		}
	}
	if spec.target == "" {
		expected := map[string]string{"plugin": "init or validate", "marketplace": "build or validate", "ax": "static, conformance, behavioral, adversarial, or report", "ownership-review": "prepare or verify"}[key]
		return a.usage(key, fmt.Sprintf("%s: expected %s", key, expected))
	}
	options, err := parseOptions(key, tokens)
	if err != nil {
		var usage *usageError
		if errors.As(err, &usage) {
			return a.usage(usage.key, usage.message)
		}
		return a.usage(key, err.Error())
	}
	switch first {
	case "plugin":
		return a.plugin(key, options)
	case "marketplace":
		return a.marketplace(key, options)
	case "ax":
		return a.ax(key, second, options)
	case "adopt":
		return a.adopt(key, options)
	default:
		return a.ownership(key, options)
	}
}

func (a *app) plugin(key string, options parsed) int {
	repoPath := absolute(options.target)
	if key == "plugin validate" {
		result := plugin.ValidateRepoLayout(repoPath, plugin.ValidateOptions{})
		a.printJSON(result)
		if result.Valid {
			return 0
		}
		return 1
	}
	created := false
	info, err := os.Stat(repoPath)
	switch {
	case errors.Is(err, os.ErrNotExist):
		if err := os.MkdirAll(repoPath, 0o755); err != nil {
			fmt.Fprintf(a.stderr, "right-ax plugin init: cannot create target directory %s: %v\n", repoPath, err)
			return verdict.ExitUsage
		}
		created = true
	case err != nil || !info.IsDir():
		fmt.Fprintf(a.stderr, "right-ax plugin init: target is not a directory: %s\n", repoPath)
		return verdict.ExitUsage
	}
	manifestPath := filepath.Join(repoPath, "plugin.json")
	if _, err := os.Stat(manifestPath); err == nil && !options.bools["force"] {
		fmt.Fprintf(a.stderr, "right-ax plugin init: %s already exists; pass --force to overwrite it\n", manifestPath)
		return verdict.ExitUsage
	}
	scaffold := plugin.ScaffoldOptions{
		Name: options.opt("name", ""), Version: options.opt("version", ""), Description: options.opt("description", ""),
		License: options.opt("license", ""), Homepage: options.opt("homepage", ""), McpCommand: options.opt("mcp-command", ""),
		SkillName: options.opt("skill-name", ""), Cli: options.opt("cli", ""), SkillDescription: options.opt("skill-description", ""),
		Commands: list(options.opt("commands", "")), HookArgs: options.opt("hook-args", ""), ReferencedFiles: []string{},
	}
	if options.hasValue["hook-events"] {
		scaffold.HookEvents = list(options.opt("hook-events", ""))
	}
	result, err := plugin.ScaffoldPlugin(repoPath, scaffold)
	if err != nil {
		if created {
			_ = os.Remove(repoPath) // only succeeds while still empty
		}
		fmt.Fprintf(a.stderr, "right-ax plugin init: %v\n", err)
		return verdict.ExitUsage
	}
	fmt.Fprintf(a.stdout, "right-ax plugin init: wrote %d file(s)\n", len(result.Written))
	for _, file := range result.Written {
		fmt.Fprintf(a.stdout, "  - %s\n", file)
	}
	return 0
}

func (a *app) marketplace(key string, options parsed) int {
	sources := absolute(options.opt("sources", "marketplace/plugins.json"))
	out := absolute(options.opt("out", "."))
	if key == "marketplace build" {
		result, err := marketplace.Build(marketplace.BuildOptions{SourcesPath: sources, OutDir: out, Check: options.bools["check"]})
		a.printJSON(result)
		if err != nil {
			fmt.Fprintf(a.stderr, "right-ax marketplace build: %v\n", err)
			return 1
		}
		if result.Ok {
			return 0
		}
		return 1
	}
	result, err := marketplace.Validate(marketplace.ValidateOptions{SourcesPath: sources, OutDir: out, Workspace: options.opt("workspace", ""), Fetch: options.bools["fetch"], SkipDrift: options.bools["no-drift"]})
	a.printJSON(result)
	if err != nil {
		fmt.Fprintf(a.stderr, "right-ax marketplace validate: %v\n", err)
		return 1
	}
	if result.Valid {
		return 0
	}
	return 1
}

func (a *app) trials(key string, options parsed) (int, bool) {
	k, err := strconv.Atoi(options.opt("k", "3"))
	if err != nil || k < 1 {
		a.usage(key, key+": --k must be a whole number of at least 1")
		return 0, false
	}
	return k, true
}

func (a *app) ax(key, sub string, options parsed) int {
	repoPath := absolute(options.target)
	loaded := manifest.Load(repoPath)
	if loaded.Manifest == nil {
		fmt.Fprintf(a.stderr, "right-ax: invalid or missing .rightax.json at %s\n", loaded.Path)
		for _, problem := range loaded.Errors {
			fmt.Fprintf(a.stderr, "  - %s\n", problem)
		}
		return verdict.ExitUsage
	}
	m := loaded.Manifest
	artifactRoot := options.opt("artifact-root", "")
	needArtifact := func(what string) (int, bool) {
		if artifactRoot != "" {
			return 0, true
		}
		return a.usage(key, what+"; --artifact-root <external clean-room directory> is required"), false
	}
	scenariosDir := filepath.Join(repoPath, filepath.FromSlash(m.Ax.ScenariosDir))
	hasMCP, hasCLI := m.Surfaces.MCP != nil, m.Surfaces.CLI != nil

	switch sub {
	case "static":
		if hasMCP {
			if code, ok := needArtifact("ax static with an MCP surface"); !ok {
				return code
			}
		}
		result := static.Run(static.Options{RepoPath: repoPath, Manifest: m, ArtifactRoot: artifactRoot})
		a.printJSON(result)
		return result.Verdict.ExitCode()
	case "conformance":
		profile := options.opt("profile", conformance.ProfileAll)
		if profile != conformance.ProfileAll && profile != conformance.ProfileMCP && profile != conformance.ProfileCLI {
			return a.usage(key, "ax conformance: --profile must be mcp, cli or all")
		}
		if (profile == conformance.ProfileMCP && !hasMCP) || (profile == conformance.ProfileCLI && !hasCLI) || (!hasMCP && !hasCLI) {
			return a.usage(key, "ax conformance requires the manifest to declare the surface being checked (surfaces.mcp or surfaces.cli)")
		}
		if code, ok := needArtifact("ax conformance"); !ok {
			return code
		}
		result := conformance.Run(conformance.Options{RepoPath: repoPath, Manifest: m, ArtifactRoot: artifactRoot, Profile: profile})
		a.printJSON(result)
		return result.Verdict.ExitCode()
	case "behavioral":
		var result *behavioral.Report
		if options.bools["matrix"] {
			if m.Ax.Matrix == nil {
				return a.usage(key, "ax behavioral --matrix requires ax.matrix in the manifest")
			}
			if code, ok := needArtifact("ax behavioral --matrix"); !ok {
				return code
			}
			result = behavioral.RunMatrix(behavioral.MatrixOptions{RepoPath: repoPath, ArtifactRoot: artifactRoot, ScenariosDir: scenariosDir, Matrix: m.Ax.Matrix})
		} else {
			k, ok := a.trials(key, options)
			if !ok {
				return verdict.ExitUsage
			}
			result = behavioral.RunStub(scenariosDir, k)
		}
		a.printJSON(result)
		return result.Verdict.ExitCode()
	case "adversarial":
		if m.Ax.Adversarial == nil {
			return a.usage(key, "ax adversarial requires ax.adversarial in the manifest")
		}
		if !hasMCP {
			return a.usage(key, "ax adversarial requires a manifest MCP surface")
		}
		if code, ok := needArtifact("ax adversarial"); !ok {
			return code
		}
		result := adversarial.Run(adversarial.Options{RepoPath: repoPath, Manifest: m, ArtifactRoot: artifactRoot, CasesDir: filepath.Join(repoPath, filepath.FromSlash(m.Ax.Adversarial.CasesDir))})
		a.printJSON(result)
		return result.Verdict.ExitCode()
	}

	// report: every gate the manifest configures.
	format := options.opt("format", "json")
	if !contains([]string{"json", "sarif", "markdown", "md"}, format) {
		return a.usage(key, "ax report: --format must be json, sarif or markdown")
	}
	k, ok := a.trials(key, options)
	if !ok {
		return verdict.ExitUsage
	}
	runAdversarial := m.Configured("adversarial") && m.Ax.Adversarial != nil
	if (hasMCP && m.Configured("static")) || ((hasMCP || hasCLI) && m.Configured("conformance")) || runAdversarial || (m.Configured("behavioral") && m.Ax.Matrix != nil) {
		if code, ok := needArtifact("ax report"); !ok {
			return code
		}
	}
	var inputs report.Inputs
	if m.Configured("static") {
		inputs.Static = static.Run(static.Options{RepoPath: repoPath, Manifest: m, ArtifactRoot: artifactRoot})
	}
	if m.Configured("conformance") {
		inputs.Conformance = conformance.Run(conformance.Options{RepoPath: repoPath, Manifest: m, ArtifactRoot: artifactRoot})
	}
	if m.Configured("behavioral") {
		if m.Ax.Matrix != nil {
			inputs.Behavioral = behavioral.RunMatrix(behavioral.MatrixOptions{RepoPath: repoPath, ArtifactRoot: artifactRoot, ScenariosDir: scenariosDir, Matrix: m.Ax.Matrix})
		} else {
			inputs.Behavioral = behavioral.RunStub(scenariosDir, k)
		}
	}
	if runAdversarial {
		inputs.Adversarial = adversarial.Run(adversarial.Options{RepoPath: repoPath, Manifest: m, ArtifactRoot: artifactRoot, CasesDir: filepath.Join(repoPath, filepath.FromSlash(m.Ax.Adversarial.CasesDir))})
	}
	scorecard := report.Aggregate(m, inputs)
	switch format {
	case "sarif":
		a.printJSON(report.ToSarif(inputs))
	case "markdown", "md":
		fmt.Fprintln(a.stdout, report.Markdown(scorecard))
	default:
		a.printJSON(scorecard)
	}
	return report.ExitCode(scorecard)
}

func (a *app) adopt(key string, options parsed) int {
	settings := adopt.Options{ScenariosDir: options.opt("scenarios-dir", ""), DryRun: options.bools["dry-run"]}
	serveArgs := options.values["serve-arg"]
	if options.hasValue["serve"] {
		program := options.opt("serve", "")
		if program == "" {
			return a.usage(key, "--serve requires one program token")
		}
		args := []string{}
		for _, value := range serveArgs {
			if value == "" {
				return a.usage(key, "--serve-arg requires one argv token")
			}
			args = append(args, value)
		}
		settings.Serve = &adopt.Serve{Command: program, Args: args}
	} else if len(serveArgs) > 0 {
		return a.usage(key, "--serve-arg requires --serve <program>")
	}
	result := adopt.Repo(absolute(options.target), settings)
	a.printJSON(result)
	if result.Ok {
		return 0
	}
	return 1
}

func (a *app) ownership(key string, options parsed) int {
	if key == "ownership-review prepare" {
		base, head := options.opt("base", ""), options.opt("head", "")
		if base == "" || head == "" {
			return a.usage(key, "ownership-review prepare requires --base <commit> and --head <commit>")
		}
		packet, err := ownership.BuildPacket(absolute(options.target), base, head)
		if err != nil {
			fmt.Fprintf(a.stderr, "right-ax ownership-review prepare: %v\n", err)
			return 1
		}
		if out := options.opt("out", ""); out != "" {
			if err := ownership.WritePacket(absolute(out), packet); err != nil {
				fmt.Fprintf(a.stderr, "right-ax ownership-review prepare: %v\n", err)
				return 1
			}
			return 0
		}
		a.printJSON(packet)
		return 0
	}
	packetPath, receiptPath := options.opt("packet", ""), options.opt("receipt", "")
	if packetPath == "" || receiptPath == "" {
		return a.usage(key, "ownership-review verify requires --packet <file> and --receipt <file>")
	}
	raw, err := ownership.ReadJSON(absolute(packetPath))
	if err != nil {
		fmt.Fprintf(a.stderr, "right-ax ownership-review verify: %v\n", err)
		return 1
	}
	packet, err := ownership.AssertPacket(raw)
	if err != nil {
		fmt.Fprintf(a.stderr, "right-ax ownership-review verify: %v\n", err)
		return 1
	}
	receipt, err := ownership.ReadJSON(absolute(receiptPath))
	if err != nil {
		fmt.Fprintf(a.stderr, "right-ax ownership-review verify: %v\n", err)
		return 1
	}
	result := ownership.ValidateReceipt(packet, receipt)
	a.printJSON(result)
	if result.Valid {
		return 0
	}
	return verdict.ExitUsage
}

package plugininstall

import (
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"slices"
	"strings"
)

// Exit codes of the command.
const (
	ExitOK         = 0 // done, or planned; hooks can still wait for the user's approval
	ExitFailed     = 1 // a registration is not in place
	ExitUsage      = 2 // the arguments or the product description are wrong; nothing was done
	ExitRegistered = 3 // registered and read back; an earlier registration is still there
)

// Report is what the command prints, one JSON object on stdout.
type Report struct {
	SchemaVersion int    `json:"schemaVersion"`
	Kind          string `json:"kind"`
	Product       string `json:"product"`
	Version       string `json:"version"`
	HostOperation
	Profiles []ProfileOperation `json:"profiles,omitempty"`
}

const usage = `Usage: right-plugin assemble --spec FILE --source DIR --out DIR [--version VER] [--platform OS]
       right-plugin install|refresh|repair|uninstall|status --product FILE --current DIR
         [--client ID[,ID]] [--profile DIR]... [--find-profiles] [--home DIR] [--confirm]
Without --confirm nothing is run or written.
`

// RunCLI is the command. newEnv makes the environment it works in.
func RunCLI(args []string, out, errOut io.Writer, newEnv func(p Product, home, current string) HostEnv) int {
	refuse := func(why any) int {
		fmt.Fprintf(errOut, "right-plugin: %v\n%s", why, usage)
		return ExitUsage
	}
	if len(args) > 0 && args[0] == "assemble" {
		return runAssembleCLI(args[1:], out, errOut)
	}
	if len(args) == 0 || !slices.Contains([]string{OpInstall, OpRefresh, OpRepair, OpUninstall, "status"}, args[0]) {
		return refuse("name an operation")
	}
	op := args[0]
	var profiles []string
	fs := flag.NewFlagSet("right-plugin", flag.ContinueOnError)
	fs.SetOutput(io.Discard)
	productFile := fs.String("product", "", "")
	current := fs.String("current", "", "")
	clients := fs.String("client", "", "")
	homeFlag := fs.String("home", "", "")
	find := fs.Bool("find-profiles", false, "")
	confirm := fs.Bool("confirm", false, "")
	fs.Func("profile", "", func(dir string) error {
		abs, err := filepath.Abs(dir)
		profiles = append(profiles, abs)
		return err
	})
	if err := fs.Parse(args[1:]); err != nil || fs.NArg() != 0 {
		return refuse("unknown argument")
	}
	if *productFile == "" || *current == "" {
		return refuse("--product and --current are needed")
	}
	raw, err := os.ReadFile(*productFile)
	if err != nil {
		return refuse(err)
	}
	product, err := ParseProduct(raw)
	if err != nil {
		return refuse(err)
	}
	root, err := filepath.Abs(*current)
	if err != nil {
		return refuse(err)
	}
	home := *homeFlag
	if home == "" {
		if home, err = os.UserHomeDir(); err != nil {
			return refuse(err)
		}
	}
	env := newEnv(product, home, root)
	if *homeFlag != "" {
		env.ConfigRoots = nil
	}
	specs := product.Hosts()
	opts := HostOperationOptions{Confirm: *confirm}
	if *clients != "" {
		opts.Only = strings.Split(*clients, ",")
	}
	selected, err := selectHosts(specs, opts.Only)
	if err != nil {
		return refuse(err)
	}
	report := Report{SchemaVersion: 1, Kind: "right-plugin", Product: product.ID, Version: env.SourceVersion()}
	if op == "status" {
		report.HostOperation = HostOperation{Operation: op, Status: "complete", Steps: []HostStep{}, Hosts: HostStatuses(selected, env)}
	} else if report.HostOperation, err = RunHostOperation(specs, env, op, opts); err != nil {
		report.HostOperation = HostOperation{Operation: op, Confirmed: *confirm, Status: "failed", Steps: []HostStep{}, Hosts: []HostStatus{}, Problems: []string{err.Error()}}
	}
	if *find {
		profiles = append(profiles, FindClaudeProfiles(home)...)
	}
	if slices.ContainsFunc(selected, func(s HostSpec) bool { return s.ID == "claude-code" }) {
		report.Profiles = runMoreProfiles(specs, env, op, *confirm, profiles)
	}
	enc := json.NewEncoder(out)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", "  ")
	if err := enc.Encode(report); err != nil {
		return ExitFailed
	}
	code := exitCode(report.Status)
	for _, p := range report.Profiles {
		if c := exitCode(p.Status); c == ExitFailed || code == ExitOK {
			code = c
		}
	}
	return code
}

// runMoreProfiles leaves out the profile the first run was for, and doubles.
func runMoreProfiles(specs []HostSpec, env HostEnv, op string, confirm bool, dirs []string) []ProfileOperation {
	standard := hostPath(env.Home, ".claude")
	done := []string{env.ConfigPath(".claude")}
	var more []string
	for _, dir := range dirs {
		if dir == "" || hostSamePath(dir, standard) {
			dir = ""
		}
		folder := dir
		if folder == "" {
			folder = standard
		}
		if slices.ContainsFunc(done, func(d string) bool { return hostSamePath(d, folder) }) {
			continue
		}
		done, more = append(done, folder), append(more, dir)
	}
	if op != "status" {
		return RunClaudeProfiles(specs, env, op, confirm, more)
	}
	var out []ProfileOperation
	for _, dir := range more {
		own := env.forClaudeProfile(dir)
		spec, _ := FindHost(specs, "claude-code")
		out = append(out, ProfileOperation{Dir: dir, HostOperation: HostOperation{Operation: op, Status: "complete", Steps: []HostStep{}, Hosts: []HostStatus{ProbeHost(spec, own)}}})
	}
	return out
}

func exitCode(status string) int {
	switch status {
	case "failed":
		return ExitFailed
	case "registered":
		return ExitRegistered
	}
	return ExitOK
}

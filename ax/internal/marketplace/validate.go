package marketplace

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path"
	"path/filepath"
	"regexp"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/ax/internal/pathsafe"
	"github.com/bogusyogi/rightkit/ax/internal/plugin"
)

const gitTimeout = 180 * time.Second

var versionRefPattern = regexp.MustCompile(`^v?\d`)

// ValidateOptions configures Validate.
type ValidateOptions struct {
	SourcesPath string
	OutDir      string
	Workspace   string // "" = not given
	Fetch       bool
	SkipDrift   bool

	allowFileURLs bool // tests only
}

// Waiver records errors accepted through knownIssues.
type Waiver struct {
	Errors int    `json:"errors"`
	Reason string `json:"reason"`
}

// Record is the outcome for one plugin on one host.
type Record struct {
	Plugin   string           `json:"plugin"`
	Host     string           `json:"host"`
	Valid    bool             `json:"valid"`
	Source   *string          `json:"source"`
	Findings []plugin.Finding `json:"findings"`
	Waived   *Waiver          `json:"waived,omitempty"`
}

// ValidateResult is what `marketplace validate` prints.
type ValidateResult struct {
	Valid    bool             `json:"valid"`
	Plugins  []Record         `json:"plugins"`
	Findings []plugin.Finding `json:"findings"`
}

func exists(name string) bool {
	_, err := os.Stat(name)
	return err == nil
}

func repoDirName(url string) string {
	return strings.TrimSuffix(path.Base(strings.TrimRight(url, "/")), ".git")
}

func runGit(args ...string) error {
	ctx, cancel := context.WithTimeout(context.Background(), gitTimeout)
	defer cancel()
	command := exec.CommandContext(ctx, "git", args...)
	command.Env = append(os.Environ(), "GIT_TERMINAL_PROMPT=0")
	command.WaitDelay = 5 * time.Second
	var stderr strings.Builder
	command.Stderr = &stderr
	err := command.Run()
	if err == nil {
		return nil
	}
	if ctx.Err() != nil {
		return errors.New("spawnSync git ETIMEDOUT")
	}
	var exit *exec.ExitError
	if !errors.As(err, &exit) {
		return err
	}
	return fmt.Errorf("Command failed: git %s\n%s", strings.Join(args, " "), stderr.String())
}

func gitClone(entry Entry, parentDir string) (string, error) {
	dest := filepath.Join(parentDir, repoDirName(entry.URL))
	if entry.SHA != "" {
		if err := runGit("clone", "--quiet", entry.URL, dest); err != nil {
			return "", err
		}
		if err := runGit("-C", dest, "checkout", "--quiet", entry.SHA); err != nil {
			return "", err
		}
		return dest, nil
	}
	if err := runGit("clone", "--quiet", "--depth", "1", "--branch", entry.Ref, entry.URL, dest); err != nil {
		return "", err
	}
	return dest, nil
}

// WorkspaceIsMarketplaceRoot reports whether workspace is the marketplace
// repository itself (the source list lives inside it) rather than a directory
// of checkouts.
func WorkspaceIsMarketplaceRoot(workspace, sourcesPath string) bool {
	if workspace == "" || sourcesPath == "" {
		return false
	}
	root, err := filepath.Abs(workspace)
	if err != nil {
		return false
	}
	sources, err := filepath.Abs(sourcesPath)
	if err != nil {
		return false
	}
	return strings.HasPrefix(sources, root+string(filepath.Separator))
}

type resolver struct {
	opts       ValidateOptions
	cloneCache map[string]string
	tempParent string
}

// resolve finds an entry's plugin root for one host on this machine, and says
// where it came from.
//
//	local:     a plugin vendored in the marketplace repository. Resolved inside
//	           the marketplace root: --workspace when that IS the marketplace
//	           repository, else --out. No clone, no other checkout; symlinks
//	           that leave the root are refused.
//	workspace: one checkout per repository, named after the repository, or the
//	           marketplace repository root itself, in which case its own name
//	           matches its own entry and other repositories are looked up beside
//	           it. Validates the checked-out working tree, not necessarily ref.
//	fetch:     shallow-clones ref (or checks out sha) into a temp directory.
func (r *resolver) resolve(entry Entry, spec HostSpec) (string, string, error) {
	workspace := r.opts.Workspace
	if spec.Local != "" {
		base := r.opts.OutDir
		if WorkspaceIsMarketplaceRoot(workspace, r.opts.SourcesPath) {
			base = workspace
		}
		if base == "" {
			return "", "", errors.New("cannot resolve a local path: pass --out <marketplace repository root> or --workspace <marketplace repository root>")
		}
		root, err := filepath.Abs(base)
		if err != nil {
			return "", "", err
		}
		if !exists(root) {
			return "", "", fmt.Errorf("no marketplace repository at %s", root)
		}
		if pathsafe.ResolvesOutsideRoot(spec.Local, root) {
			return "", "", fmt.Errorf("local path %s escapes the marketplace repository", spec.Local)
		}
		pluginRoot := filepath.Join(root, filepath.FromSlash(strings.TrimPrefix(spec.Local, "./")))
		if !exists(pluginRoot) {
			return "", "", fmt.Errorf("local path %s does not exist in the marketplace repository %s", spec.Local, root)
		}
		return pluginRoot, fmt.Sprintf("local %s in marketplace repository %s", spec.Local, root), nil
	}
	var repoRoot, source string
	switch {
	case r.opts.Fetch:
		revision := entry.SHA
		if revision == "" {
			revision = entry.Ref
		}
		key := entry.URL + "#" + revision
		cached, ok := r.cloneCache[key]
		if !ok {
			cloned, err := gitClone(entry, r.tempParent)
			if err != nil {
				return "", "", err
			}
			r.cloneCache[key] = cloned
			cached = cloned
		}
		repoRoot = cached
		source = fmt.Sprintf("cloned %s @ %s", entry.URL, revision)
	case workspace != "":
		base, err := filepath.Abs(workspace)
		if err != nil {
			return "", "", err
		}
		name := repoDirName(entry.URL)
		candidates := []string{filepath.Join(base, name)}
		if WorkspaceIsMarketplaceRoot(workspace, r.opts.SourcesPath) {
			candidates = append(candidates, filepath.Join(filepath.Dir(base), name))
			if filepath.Base(base) == name {
				candidates = append([]string{base}, candidates...)
			}
		}
		repoRoot = candidates[0]
		for _, candidate := range candidates {
			if exists(candidate) {
				repoRoot = candidate
				break
			}
		}
		source = fmt.Sprintf("workspace checkout %s (working tree, not ref %s)", repoRoot, entry.Ref)
		if !exists(repoRoot) {
			return "", "", fmt.Errorf("no checkout at %s", repoRoot)
		}
	default:
		return "", "", errors.New("cannot resolve: pass --workspace <dir of checkouts> or --fetch")
	}
	if pathsafe.ResolvesOutsideRoot(spec.Path, repoRoot) {
		return "", "", fmt.Errorf("path %s escapes the repository", spec.Path)
	}
	pluginRoot := repoRoot
	if spec.Path != "." {
		pluginRoot = filepath.Join(repoRoot, filepath.FromSlash(spec.Path))
	}
	if !exists(pluginRoot) {
		return "", "", fmt.Errorf("path %s does not exist in %s", spec.Path, source)
	}
	return pluginRoot, source, nil
}

// detectLayout names the layout of a plugin root: portable (plugin.json),
// host-native (only that host's manifest) or none.
func detectLayout(root string) string {
	switch {
	case exists(filepath.Join(root, "plugin.json")):
		return "portable"
	case exists(filepath.Join(root, ".claude-plugin", "plugin.json")):
		return "claude-native"
	case exists(filepath.Join(root, ".codex-plugin", "plugin.json")):
		return "codex-native"
	}
	return "none"
}

// manifestIdentity is the first manifest present, decoded; nil when there is
// none or it cannot be parsed.
func manifestIdentity(root string) any {
	for _, rel := range []string{"plugin.json", ".claude-plugin/plugin.json", ".codex-plugin/plugin.json"} {
		name := filepath.Join(root, filepath.FromSlash(rel))
		if !exists(name) {
			continue
		}
		data, err := os.ReadFile(name)
		if err != nil {
			return nil
		}
		value, err := decodeOrdered(data)
		if err != nil {
			return nil
		}
		return value
	}
	return nil
}

func (r *resolver) check(entry Entry, spec HostSpec, record *Record) {
	pluginRoot, source, err := r.resolve(entry, spec)
	if err != nil {
		record.Findings = append(record.Findings, newFinding("marketplace-plugin-unresolved", "error", "listed plugin could not be resolved", entry.Name+"/"+spec.Host+": "+err.Error(), "fix url/ref/path/local, or pass --workspace / --fetch"))
		return
	}
	record.Source = &source
	for _, item := range plugin.ValidateRepoLayout(pluginRoot, plugin.ValidateOptions{}).Findings {
		if item.Severity != "info" {
			record.Findings = append(record.Findings, item)
		}
	}
	listed := spec.Local
	if listed == "" {
		listed = spec.Path
	}
	layout := detectLayout(pluginRoot)
	if layout == "none" {
		record.Findings = append(record.Findings, newFinding("marketplace-plugin-layout", "error", "no plugin manifest found at the listed path", entry.Name+"/"+spec.Host+": "+listed, "point path at the directory holding plugin.json, .claude-plugin/ or .codex-plugin/"))
	}
	if identity := manifestIdentity(pluginRoot); truthy(identity) {
		var name, version any
		hasName := false
		if manifest, ok := identity.(*object); ok {
			name, hasName = manifest.get("name")
			version, _ = manifest.get("version")
		}
		if text, ok := name.(string); !ok || text != entry.Name {
			record.Findings = append(record.Findings, newFinding("marketplace-plugin-name", "error", "plugin manifest name differs from the marketplace entry", jsString(name, hasName)+" vs "+entry.Name, "use the manifest's name in marketplace/plugins.json"))
		}
		if entry.Version != "" && truthy(version) {
			if text, ok := version.(string); !ok || text != entry.Version {
				record.Findings = append(record.Findings, newFinding("marketplace-plugin-version", "error", "plugin manifest version differs from the marketplace entry", jsString(version, true)+" vs "+entry.Version, "update the entry's version or release the plugin"))
			}
		}
	}
	if spec.Host == HostClaude && layout == "codex-native" {
		record.Findings = append(record.Findings, newFinding("marketplace-plugin-layout", "error", "claude host points at a Codex-only plugin root", listed, "point hosts.claude.path at a root with plugin.json or .claude-plugin/plugin.json"))
	}
}

// Validate is the full check: source list valid, generated manifests in sync,
// every listed plugin resolves and passes plugin validation (description gate
// included), its manifest name equals the entry name and its version the
// entry's. The error is a failure of the run itself; the result is then not
// Valid.
func Validate(opts ValidateOptions) (ValidateResult, error) {
	result := ValidateResult{Plugins: []Record{}, Findings: []plugin.Finding{}}
	findings := []plugin.Finding{}
	if !opts.SkipDrift && opts.OutDir != "" {
		built, err := Build(BuildOptions{SourcesPath: opts.SourcesPath, OutDir: opts.OutDir, Check: true, allowFileURLs: opts.allowFileURLs})
		if err != nil {
			return result, err
		}
		findings = append(findings, built.Findings...)
	}
	list, listFindings := ReadSourceList(opts.SourcesPath, opts.allowFileURLs)
	if list == nil {
		result.Findings = dedupe(append(listFindings, findings...))
		return result, nil
	}
	r := &resolver{opts: opts, cloneCache: map[string]string{}}
	if opts.Fetch {
		temp, err := os.MkdirTemp("", "right-ax-marketplace-")
		if err != nil {
			return result, err
		}
		defer os.RemoveAll(temp)
		r.tempParent = temp
	}
	failed := false
	for _, entry := range list.Plugins {
		for _, spec := range entry.Hosts {
			record := Record{Plugin: entry.Name, Host: spec.Host, Findings: []plugin.Finding{}}
			r.check(entry, spec, &record)
			errorCount := 0
			waivable := true
			for _, item := range record.Findings {
				if item.Severity != "error" {
					continue
				}
				errorCount++
				// Identity and resolution errors (marketplace-plugin-*) are never waivable.
				if strings.HasPrefix(item.RuleID, "marketplace-plugin-") {
					waivable = false
				}
			}
			if errorCount > 0 && entry.KnownIssues != "" && waivable {
				// A waiver never hides the errors: they stay in record.Findings and the
				// waiver is itself reported, so the listing reads "known red", not "clean".
				record.Waived = &Waiver{Errors: errorCount, Reason: entry.KnownIssues}
				findings = append(findings, newFinding("marketplace-waived", "warning", fmt.Sprintf("%s/%s: %d plugin validate error(s) waived by knownIssues", entry.Name, spec.Host, errorCount), entry.KnownIssues, "fix the plugin and remove knownIssues"))
			}
			record.Valid = errorCount == 0 || record.Waived != nil
			if record.Valid && entry.Ref != "" && !versionRefPattern.MatchString(entry.Ref) && entry.SHA == "" {
				findings = append(findings, newFinding("marketplace-floating-ref", "info", "entry tracks a branch, so installs follow its head", entry.Name+": "+entry.Ref, "pin a tag or sha for reproducible installs"))
			}
			if !record.Valid {
				failed = true
			}
			result.Plugins = append(result.Plugins, record)
		}
	}
	result.Findings = dedupe(append(listFindings, findings...))
	result.Valid = !failed && !hasError(result.Findings)
	return result, nil
}

func dedupe(items []plugin.Finding) []plugin.Finding {
	seen := map[string]bool{}
	out := []plugin.Finding{}
	for _, item := range items {
		key := item.RuleID + "|" + item.Evidence
		if seen[key] {
			continue
		}
		seen[key] = true
		out = append(out, item)
	}
	return out
}

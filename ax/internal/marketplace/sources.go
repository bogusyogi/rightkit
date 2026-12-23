// Package marketplace keeps one marketplace for the whole Right suite. The
// source of truth is a list of plugin sources (git URL + path + ref + version);
// each host's marketplace manifest is generated from it, and every listed
// plugin must resolve and pass plugin validation.
//
// Host formats (evidenced in pulse/ and legion/):
//
//	Claude  .claude-plugin/marketplace.json
//	        { "$schema"?, "name", "owner": { "name" }, "plugins": [ { "name", "source", "description" } ] }
//	        Pulse and Legion use a relative-path source ("./plugins/claude/pulse", "./").
//	Codex   .agents/plugins/marketplace.json
//	        { "name", "plugins": [ { "name", "source": { "source": "local", "path" },
//	                                 "policy": { "installation", "authentication" }, "category" } ] }
//	        Only the `local` source is evidenced, so a Codex entry is generated
//	        only for a plugin vendored inside the marketplace repository
//	        (`hosts.codex.local`).
//
// A plugin vendored inside the marketplace repository is listed with
// `hosts.<host>.local: "./plugins/<name>"`. Plugins that live in other
// repositories use the Claude remote source objects { source: "url", url, ref }
// and { source: "git-subdir", url, path, ref }. Those two shapes are NOT
// evidenced by a file in this workspace; they come from Claude Code's
// marketplace documentation.
package marketplace

import (
	"encoding/json"
	"fmt"
	"os"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/bogusyogi/rightkit/ax/internal/plugin"
)

// The source list schema and the generated manifests.
const (
	SourceListSchemaVersion = 1
	ClaudeMarketplacePath   = ".claude-plugin/marketplace.json"
	CodexMarketplacePath    = ".agents/plugins/marketplace.json"
	ClaudeMarketplaceSchema = "https://json.schemastore.org/claude-code-plugin-marketplace.json"
	HostClaude              = "claude"
	HostCodex               = "codex"
)

// Hosts lists the known hosts.
var Hosts = []string{HostClaude, HostCodex}

var (
	kebabPattern      = regexp.MustCompile(`^[a-z0-9]+(?:-[a-z0-9]+)*$`)
	semverPattern     = regexp.MustCompile(`^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$`)
	httpsURLPattern   = regexp.MustCompile(`^https://[A-Za-z0-9.-]+(?::\d+)?/[^?#]+$`)
	fileURLPattern    = regexp.MustCompile(`^file:///[^?#]+$`)
	userinfoPattern   = regexp.MustCompile(`^https://[^/]*@`)
	credentialPattern = regexp.MustCompile(`//[^@/]*@`)
	shaPattern        = regexp.MustCompile(`^[0-9a-f]{40}$`)
	drivePattern      = regexp.MustCompile(`^[A-Za-z]:`)
)

// HostSpec is one entry of hosts. An empty string means the field is absent.
type HostSpec struct {
	Host  string
	Path  string
	Local string
}

// Entry is one validated plugin source. An empty string means the field is
// absent. Hosts keeps the order of the source list.
type Entry struct {
	Name        string
	Description string
	URL         string
	Ref         string
	SHA         string
	Version     string
	Category    string
	KnownIssues string
	Hosts       []HostSpec
}

func (e Entry) host(name string) (HostSpec, bool) {
	for _, spec := range e.Hosts {
		if spec.Host == name {
			return spec, true
		}
	}
	return HostSpec{}, false
}

// SourceList is a source list that passed validation.
type SourceList struct {
	Name      string
	OwnerName string
	Plugins   []Entry
}

func newFinding(ruleID, severity, claim, evidence, remediation string) plugin.Finding {
	return plugin.Finding{RuleID: ruleID, Severity: severity, Claim: claim, Evidence: evidence, Remediation: &remediation}
}

func hasError(findings []plugin.Finding) bool {
	return slices.ContainsFunc(findings, func(item plugin.Finding) bool { return item.Severity == "error" })
}

func validRelativePath(value string) bool {
	if value == "" {
		return false
	}
	if value == "." {
		return true
	}
	if strings.Contains(value, `\`) || strings.HasPrefix(value, "/") || drivePattern.MatchString(value) {
		return false
	}
	for _, part := range strings.Split(value, "/") {
		if part == "" || part == "." || part == ".." {
			return false
		}
	}
	return true
}

func validRelativeDotPath(value string) bool {
	rest, ok := strings.CutPrefix(value, "./")
	return ok && validRelativePath(rest)
}

// ParseSourceList validates the source list text. The list is nil when any
// finding is an error. The returned error is a JSON syntax error.
func ParseSourceList(data []byte, allowFileURLs bool) (*SourceList, []plugin.Finding, error) {
	input, err := decodeOrdered(data)
	if err != nil {
		return nil, nil, err
	}
	list, findings := parseValue(input, allowFileURLs)
	return list, findings, nil
}

func parseValue(value any, allowFileURLs bool) (*SourceList, []plugin.Finding) {
	findings := []plugin.Finding{}
	bad := func(claim, evidence, remediation string) {
		findings = append(findings, newFinding("marketplace-sources", "error", claim, evidence, remediation))
	}
	input, ok := value.(*object)
	if !ok {
		bad("plugin source list must be a JSON object", jsType(value, true), "start from marketplace/plugins.json")
		return nil, findings
	}
	version, hasVersion := input.get("schemaVersion")
	number, isNumber := version.(json.Number)
	matches := false
	if isNumber {
		parsed, err := strconv.ParseFloat(number.String(), 64)
		matches = err == nil && parsed == SourceListSchemaVersion
	}
	if !matches {
		bad(fmt.Sprintf("schemaVersion must be %d", SourceListSchemaVersion), jsString(version, hasVersion), "set schemaVersion: 1")
	}
	name, hasName := input.get("name")
	if text, isText := name.(string); !isText || !kebabPattern.MatchString(text) {
		bad("marketplace name must be lowercase kebab-case", quoted(name, hasName), `for example "right-suite"`)
	}
	owner, hasOwner := input.get("owner")
	ownerObject, isOwner := owner.(*object)
	if !isOwner || jsTrim(ownerObject.text("name")) == "" {
		bad("owner.name is required", quoted(owner, hasOwner), `set owner: { "name": "Orthic Labs" }`)
	}
	plugins, hasPlugins := input.get("plugins")
	items, isList := plugins.([]any)
	if !isList {
		bad("plugins must be an array", jsType(plugins, hasPlugins), "list one entry per plugin that exists")
		return nil, findings
	}
	seen := map[string]bool{}
	entries := []Entry{}
	for index, item := range items {
		at := fmt.Sprintf("plugins[%d]", index)
		entry, isEntry := item.(*object)
		if !isEntry {
			bad(at+" must be an object", jsType(item, true), "describe the plugin source")
			continue
		}
		findings = checkEntry(entry, at, seen, allowFileURLs, findings)
		entries = append(entries, typedEntry(entry))
	}
	if hasError(findings) {
		return nil, findings
	}
	return &SourceList{Name: input.text("name"), OwnerName: ownerObject.text("name"), Plugins: entries}, findings
}

func checkEntry(entry *object, at string, seen map[string]bool, allowFileURLs bool, findings []plugin.Finding) []plugin.Finding {
	bad := func(claim, evidence, remediation string) {
		findings = append(findings, newFinding("marketplace-sources", "error", claim, evidence, remediation))
	}
	name, hasName := entry.get("name")
	nameText, isName := name.(string)
	switch {
	case !isName || !kebabPattern.MatchString(nameText):
		bad(at+".name must be lowercase kebab-case", quoted(name, hasName), "use the plugin's own name")
	case seen[nameText]:
		bad(at+".name is listed twice", nameText, "one entry per plugin name")
	default:
		seen[nameText] = true
	}
	description, hasDescription := entry.get("description")
	if text, isText := description.(string); !isText || jsLength(jsTrim(text)) < 20 || strings.ContainsAny(text, "\r\n") {
		bad(at+".description must be one line of at least 20 characters", quoted(description, hasDescription), "say what the plugin lets an agent do")
	}
	// url and ref describe the plugin's own repository; an entry whose every host is `local` has none.
	hosts, hasHosts := entry.get("hosts")
	hostsObject, isHosts := hosts.(*object)
	remoteNeeded := !isHosts
	if isHosts {
		for _, key := range hostsObject.keys {
			spec, isSpec := hostsObject.values[key].(*object)
			if !isSpec {
				remoteNeeded = true
				continue
			}
			if _, local := spec.get("local"); !local {
				remoteNeeded = true
			}
		}
	}
	url, hasURL := entry.get("url")
	if remoteNeeded || hasURL {
		text, isText := url.(string)
		// The patterns exclude ? and #; whitespace is checked apart because RE2's \s is narrower.
		urlOk := isText && strings.IndexFunc(text, isJSSpace) < 0 &&
			(httpsURLPattern.MatchString(text) || (allowFileURLs && fileURLPattern.MatchString(text)))
		if !urlOk {
			shown := quoted(url, hasURL)
			if found := credentialPattern.FindStringIndex(shown); found != nil { // a refused URL is still evidence: never print its userinfo
				shown = shown[:found[0]] + "//***@" + shown[found[1]:]
			}
			bad(at+".url must be a public https git URL", shown, "for example https://github.com/Orthic-Labs/pulse.git")
		} else if userinfoPattern.MatchString(text) {
			masked := text
			if found := credentialPattern.FindStringIndex(text); found != nil {
				masked = text[:found[0]] + "//***@" + text[found[1]:]
			}
			bad(at+".url must not carry credentials", masked, "remove the userinfo from the URL")
		}
	}
	ref, hasRef := entry.get("ref")
	if remoteNeeded || hasRef {
		if text, isText := ref.(string); !isText || text == "" || strings.IndexFunc(text, isJSSpace) >= 0 {
			bad(at+".ref must name a branch or tag", quoted(ref, hasRef), `for example "main" or "v0.1.0"`)
		}
	}
	if sha, present := entry.get("sha"); present {
		if text, isText := sha.(string); !isText || !shaPattern.MatchString(text) {
			bad(at+".sha must be a 40-character lowercase hex commit", quoted(sha, true), "pin a full commit or remove sha")
		}
	}
	if version, present := entry.get("version"); present {
		if text, isText := version.(string); !isText || !semverPattern.MatchString(text) {
			bad(at+".version must be semver", quoted(version, true), "for example 0.1.0")
		}
	}
	if issues, present := entry.get("knownIssues"); present {
		if text, isText := issues.(string); !isText || jsLength(jsTrim(text)) < 20 {
			bad(at+".knownIssues must explain, in at least 20 characters, why plugin validate errors are waived", quoted(issues, true), "name the owner and the fix, or remove the waiver")
		}
	}
	if category, present := entry.get("category"); present {
		if text, isText := category.(string); !isText || jsTrim(text) == "" {
			bad(at+".category must be a non-empty string", quoted(category, true), `for example "productivity"`)
		}
	}
	if !isHosts || len(hostsObject.keys) == 0 {
		bad(at+".hosts needs at least one host", quoted(hosts, hasHosts), `use { "claude": { "path": "." } } or { "claude": { "local": "./plugins/name" } }; hosts: `+strings.Join(Hosts, ", "))
		return findings
	}
	for _, host := range hostsObject.keys {
		value := hostsObject.values[host]
		if !slices.Contains(Hosts, host) {
			bad(at+".hosts."+host+" is not a known host", host, "known hosts: "+strings.Join(Hosts, ", "))
			continue
		}
		spec, isSpec := value.(*object)
		if !isSpec {
			bad(at+".hosts."+host+" must be an object", jsType(value, true), `use { "path": "." } or { "local": "./plugins/name" }`)
			continue
		}
		path, hasPath := spec.get("path")
		pathText, isPath := path.(string)
		pathOk := isPath && validRelativePath(pathText)
		const pathClaim = `.path must be a relative POSIX path inside the plugin repository ("." for the root)`
		if local, present := spec.get("local"); present {
			// Vendored in the marketplace repository: refuse absolute paths, backslashes and `..`.
			if text, isText := local.(string); !isText || !validRelativeDotPath(text) {
				bad(at+".hosts."+host+".local must be a ./relative path inside the marketplace repository", quoted(local, true), "for example ./plugins/pulse; no absolute path, no .., no backslashes")
			}
			if hasPath && !pathOk {
				bad(at+".hosts."+host+pathClaim, quoted(path, true), "no leading /, no .., no backslashes")
			}
			continue
		}
		if !pathOk {
			bad(at+".hosts."+host+pathClaim, quoted(path, hasPath), "no leading /, no .., no backslashes")
		}
	}
	if claude, _ := hostsObject.get(HostClaude); !truthy(claude) {
		findings = append(findings, newFinding("marketplace-sources", "warning", at+" has no claude host, so it is absent from the Claude marketplace", entry.text("name"), "add hosts.claude"))
	}
	return findings
}

// typedEntry is used only when no finding is an error, so every present field
// already has its validated type.
func typedEntry(entry *object) Entry {
	out := Entry{
		Name:        entry.text("name"),
		Description: entry.text("description"),
		URL:         entry.text("url"),
		Ref:         entry.text("ref"),
		SHA:         entry.text("sha"),
		Version:     entry.text("version"),
		Category:    entry.text("category"),
		KnownIssues: entry.text("knownIssues"),
	}
	hosts, _ := entry.get("hosts")
	if hostsObject, ok := hosts.(*object); ok {
		for _, host := range hostsObject.keys {
			if spec, isSpec := hostsObject.values[host].(*object); isSpec {
				out.Hosts = append(out.Hosts, HostSpec{Host: host, Path: spec.text("path"), Local: spec.text("local")})
			}
		}
	}
	return out
}

// ReadSourceList reads and validates the source list file.
func ReadSourceList(sourcesPath string, allowFileURLs bool) (*SourceList, []plugin.Finding) {
	data, err := os.ReadFile(sourcesPath)
	if err == nil {
		list, findings, parseErr := ParseSourceList(data, allowFileURLs)
		if parseErr == nil {
			return list, findings
		}
		err = parseErr
	}
	return nil, []plugin.Finding{newFinding("marketplace-sources", "error", "plugin source list is missing or not valid JSON", sourcesPath+": "+err.Error(), "create marketplace/plugins.json")}
}

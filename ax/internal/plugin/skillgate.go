// Package plugin validates and scaffolds agent plugins.
package plugin

import (
	"fmt"
	"regexp"
	"strings"
	"unicode/utf16"
)

// Finding is one result of a plugin check.
type Finding struct {
	RuleID      string  `json:"ruleId"`
	Severity    string  `json:"severity"` // "error" | "warning" | "info"
	Claim       string  `json:"claim"`
	Evidence    string  `json:"evidence"`
	Remediation *string `json:"remediation"`
}

func newFinding(ruleID, severity, claim, evidence, remediation string) Finding {
	return Finding{RuleID: ruleID, Severity: severity, Claim: claim, Evidence: evidence, Remediation: &remediation}
}

// Skill description gate. A skill is only used when its one-line description
// matches what the user asks for, so the description is a gate, not prose.
// The rule is documented in packages/ax/README.md, "The description rule".
const (
	DescriptionMin  = 40
	DescriptionWarn = 300
	DescriptionMax  = 1024
)

var badFirstWords = wordSet(
	"a", "an", "the", "this", "that", "these", "those", "it", "its", "my", "our", "your", "some", "any",
	"use", "uses", "used", "using", "for", "to", "about", "with", "helps", "help", "helper", "helpers",
	"tool", "tools", "skill", "skills", "plugin", "plugins", "utility", "utilities", "wrapper", "wrappers",
	"cli", "command", "commands", "agent", "description", "todo", "tbd", "fixme", "n/a", "na", "none",
)

var genericPhrases = wordSet(
	"", "it", "this", "that", "things", "stuff", "anything", "something", "everything", "tasks", "task", "work",
	"needed", "necessary", "relevant", "appropriate", "applicable", "required", "possible", "useful", "helpful",
)

func wordSet(words ...string) map[string]bool {
	out := make(map[string]bool, len(words))
	for _, word := range words {
		out[word] = true
	}
	return out
}

var placeholderPatterns = []struct {
	pattern *regexp.Regexp
	why     string
}{
	{regexp.MustCompile(`(?i)\b(todo|tbd|fixme|xxx|lorem|ipsum)\b`), "contains a TODO/TBD/lorem marker"},
	{regexp.MustCompile(`<[^>]*>|\{\{[^}]*\}\}|\[[^\]]*\]`), "contains a template bracket (<...>, [...], {{...}})"},
	{regexp.MustCompile(`(?i)\b(describe (?:this|what|the (?:tool|skill|plugin))|your description|description here|fill in|replace this|placeholder)\b`), "reads as template text"},
	{regexp.MustCompile(`(?i)^agent-plugins\.org packaging for`), "is the scaffold fallback description"},
	{regexp.MustCompile(`(?i)\b(various|miscellaneous|assorted)[` + jsSpaceClass + `]+(tasks|things|operations|stuff)\b`), "uses filler (various tasks)"},
	{regexp.MustCompile(`(?i)\b(and more|and so on|and other things|etc\.?|stuff|things like that)\b`), "uses filler (and more / etc)"},
	{regexp.MustCompile(`(?i)\b(general[- ]purpose|all[- ]purpose|swiss[- ]army)\b`), "uses a vague category (general purpose)"},
	{regexp.MustCompile(`(?i)\bhelps? (you |users? |the user )?(with|to)\b`), "says it helps with something instead of naming what it does"},
}

var (
	// Markers that introduce the trigger clause. Each is followed by the phrases.
	triggerMarker    = regexp.MustCompile(`(?i)\b(?:use (?:this )?(?:skill )?(?:when|for|if|to)|use whenever|when the user|when a user|if the user|whenever the user|triggers? (?:on|when|for)|invoke (?:when|for|on)|activate (?:when|for|on)|asked to|asks? (?:to|for|about))\b`)
	frontmatterLine  = regexp.MustCompile(`^([A-Za-z][A-Za-z0-9_-]*):(?:[` + jsSpaceClass + `]+(.*)|[` + jsSpaceClass + `]*)$`)
	continuationLine = regexp.MustCompile(`^[` + jsSpaceClass + `]+[^` + jsSpaceClass + `]`)
	blockScalar      = regexp.MustCompile(`^[>|][+-]?$`)
	quotedPhrase     = regexp.MustCompile("[\"“`]([^\"”`]{3,80})[\"”`]")
	phraseSplit      = regexp.MustCompile(`(?i),|;|\bor\b|\band\b`)
	firstWordPattern = regexp.MustCompile(`^[A-Za-z][A-Za-z/'-]*`)
	wordPattern      = regexp.MustCompile(`[a-z0-9][a-z0-9'/-]*`)
	plainColonOrHash = regexp.MustCompile(`:[` + jsSpaceClass + `]|[` + jsSpaceClass + `]#`)
)

// RawField is one frontmatter value as written.
type RawField struct {
	Value     string
	Multiline bool
}

// Frontmatter is the parsed --- block of a markdown file.
type Frontmatter struct {
	OK     bool
	Reason string
	Fields map[string]string
	Raw    map[string]RawField
}

// ParseSkillFrontmatter reads the leading --- block.
func ParseSkillFrontmatter(text string) Frontmatter {
	normalized := strings.TrimPrefix(text, "\uFEFF")
	normalized = strings.ReplaceAll(strings.ReplaceAll(normalized, "\r\n", "\n"), "\r", "\n")
	if !strings.HasPrefix(normalized, "---\n") {
		return Frontmatter{Reason: "no frontmatter block (file must start with ---)"}
	}
	end := strings.Index(normalized[4:], "\n---")
	if end == -1 {
		return Frontmatter{Reason: "frontmatter block is not closed with ---"}
	}
	lines := strings.Split(normalized[4:4+end], "\n")
	out := Frontmatter{OK: true, Fields: map[string]string{}, Raw: map[string]RawField{}}
	for index, line := range lines {
		match := frontmatterLine.FindStringSubmatch(line)
		if match == nil {
			continue
		}
		key := match[1]
		value := strings.TrimRightFunc(match[2], isJSSpace)
		// A key with no inline value followed by an indented line is a continued
		// (multi-line) value; record that so the description rule can reject it.
		continued := index+1 < len(lines) && continuationLine.MatchString(lines[index+1])
		out.Raw[key] = RawField{Value: value, Multiline: continued || blockScalar.MatchString(value)}
		out.Fields[key] = value
	}
	return out
}

func unquote(value string) (text string, quoted, balanced bool) {
	if value == "" || (value[0] != '"' && value[0] != '\'') {
		return value, false, true
	}
	if len(value) >= 2 && value[len(value)-1] == value[0] {
		return value[1 : len(value)-1], true, true
	}
	return value[1:], true, false
}

// jsLength counts UTF-16 units, as a JavaScript string length does.
func jsLength(text string) int { return len(utf16.Encode([]rune(text))) }

func jsHead(text string, limit int) string {
	units := utf16.Encode([]rune(text))
	if len(units) <= limit {
		return text
	}
	return string(utf16.Decode(units[:limit]))
}

func triggerPhrases(description string) (marker bool, phrases int) {
	distinct := map[string]bool{}
	for _, match := range quotedPhrase.FindAllStringSubmatch(description, -1) {
		distinct[strings.ToLower(jsTrim(match[1]))] = true
	}
	location := triggerMarker.FindStringIndex(description)
	if location != nil {
		strip := strings.NewReplacer(".", "", `"`, "", "“", "", "”", "")
		for _, part := range phraseSplit.Split(description[location[1]:], -1) {
			phrase := strings.ToLower(jsTrim(strip.Replace(part)))
			if jsLength(phrase) >= 3 && !genericPhrases[phrase] {
				distinct[phrase] = true
			}
		}
	}
	return location != nil, len(distinct)
}

// CheckSkillDescription returns findings for one SKILL.md. skillDirName is the
// directory the file sits in (the skill's id), or "" to skip the name match;
// skillPath is only used in evidence text.
func CheckSkillDescription(markdown, skillDirName, skillPath string) []Finding {
	if skillPath == "" {
		skillPath = "SKILL.md"
	}
	findings := []Finding{}
	add := func(ruleID, severity, claim, evidence, remediation string) {
		findings = append(findings, newFinding(ruleID, severity, claim, evidence, remediation))
	}
	parsed := ParseSkillFrontmatter(markdown)
	if !parsed.OK {
		add("skill-frontmatter", "error", "SKILL.md has no readable frontmatter", skillPath+": "+parsed.Reason, "start SKILL.md with a --- block containing name: and description:")
		return findings
	}
	if name := parsed.Fields["name"]; name == "" {
		add("skill-frontmatter", "error", "SKILL.md frontmatter has no name", skillPath, "add name: <skill-directory-name>")
	} else if bare, _, _ := unquote(name); skillDirName != "" && bare != skillDirName {
		add("skill-frontmatter", "error", "SKILL.md name does not match its directory", fmt.Sprintf("%s: name %s vs directory %s", skillPath, quoteJSON(name), quoteJSON(skillDirName)), "make name: equal the skills/<name>/ directory name")
	}

	raw, present := parsed.Raw["description"]
	if !present || (raw.Value == "" && !raw.Multiline) {
		add("skill-description-present", "error", "SKILL.md has no description", skillPath, "add a one-line description: that says what the tool does and when to use it")
		return findings
	}
	if raw.Multiline {
		add("skill-description-one-line", "error", "skill description spans several lines", skillPath+": description uses a block scalar or continuation lines", "write the description as one physical line")
		return findings
	}

	text, quoted, balanced := unquote(raw.Value)
	if quoted && !balanced {
		add("skill-description-yaml", "error", "skill description has an unclosed quote", skillPath+": "+jsHead(raw.Value, 80), "close the quote, or drop the quotes")
	}
	if !quoted {
		if plainColonOrHash.MatchString(text) {
			add("skill-description-yaml", "error", "unquoted description is not valid YAML", skillPath+": contains ': ' or ' #' in a plain scalar", "rephrase without ': ' / ' #', or wrap the whole description in double quotes")
		}
		if text != "" && strings.IndexByte("&*!%@`|>", text[0]) >= 0 {
			add("skill-description-yaml", "error", "unquoted description starts with a YAML indicator", skillPath+": starts with "+quoteJSON(text[:1]), "start with a letter or wrap the description in double quotes")
		}
	}

	description := jsTrim(text)
	length := jsLength(description)
	if length < DescriptionMin {
		add("skill-description-length", "error", fmt.Sprintf("skill description is shorter than %d characters", DescriptionMin), fmt.Sprintf("%s: %d characters", skillPath, length), "say what the tool does and name the requests that should trigger it")
	} else if length > DescriptionMax {
		add("skill-description-length", "error", fmt.Sprintf("skill description is longer than %d characters", DescriptionMax), fmt.Sprintf("%s: %d characters", skillPath, length), "shorten to one line; move detail into the SKILL.md body")
	} else if length > DescriptionWarn {
		add("skill-description-length", "warning", fmt.Sprintf("skill description is longer than %d characters; hosts may truncate the trigger phrases", DescriptionWarn), fmt.Sprintf("%s: %d characters", skillPath, length), "keep what-it-does and the trigger phrases in the first 300 characters")
	}

	firstWord := strings.ToLower(firstWordPattern.FindString(description))
	if firstWord == "" || (len(firstWord) < 3 && firstWord != "go") || badFirstWords[firstWord] {
		add("skill-description-opening", "error", "skill description does not start with what the tool does", skillPath+": starts with "+quoteJSON(firstField(description)), "open with a verb phrase naming the capability, for example \"Scrape web pages into ...\"")
	}

	for _, entry := range placeholderPatterns {
		if entry.pattern.MatchString(description) {
			add("skill-description-vague", "error", "skill description "+entry.why, skillPath+": "+jsHead(description, 120), "replace with concrete capability and trigger text")
		}
	}
	words := wordSet(wordPattern.FindAllString(strings.ToLower(description), -1)...)
	if len(words) < 6 {
		add("skill-description-vague", "error", "skill description has fewer than 6 distinct words", fmt.Sprintf("%s: %d distinct words", skillPath, len(words)), "state what the tool does and when to use it")
	}

	marker, phrases := triggerPhrases(description)
	if phrases < 2 {
		state := "missing"
		if marker {
			state = "found"
		}
		add("skill-description-triggers", "error", "skill description names fewer than two concrete trigger phrases",
			fmt.Sprintf("%s: marker %s, %d phrase(s)", skillPath, state, phrases),
			"add a clause such as \"use when the user asks to <request>, <request>, or <request>\" with the real requests users make")
	}
	return findings
}

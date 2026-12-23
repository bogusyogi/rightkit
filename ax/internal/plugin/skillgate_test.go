package plugin

import (
	"slices"
	"strings"
	"testing"
)

const good = scrape

// skillMarkdown omits the description line when description is "".
func skillMarkdown(description, name string) string {
	lines := []string{"---", "name: " + name}
	if description != "" {
		lines = append(lines, "description: "+description)
	}
	lines = append(lines, "---", "", "# Demo", "")
	return strings.Join(lines, "\n")
}

func gate(description string) []Finding {
	return CheckSkillDescription(skillMarkdown(description, "demo"), "demo", "skills/demo/SKILL.md")
}

func wantOnly(t *testing.T, findings []Finding, rules ...string) {
	t.Helper()
	if got := errorRules(findings); !slices.Equal(got, rules) {
		t.Fatalf("got %v, want %v: %s", got, rules, describe(findings))
	}
}

func TestGoodDescriptionPasses(t *testing.T) { wantClean(t, gate(good)) }

func TestPulseDescriptionPasses(t *testing.T) { wantClean(t, gate(pulse)) }

func TestQuotedTriggers(t *testing.T) {
	wantClean(t, gate(`Scrape web pages into markdown; triggers on "scrape this site" or "crawl the docs".`))
}

func TestQuotedDescriptionWithColon(t *testing.T) {
	wantClean(t, gate(`"Scrape pages: use when the user asks to scrape a URL, crawl a site, or extract page content."`))
}

func TestFrontmatterRequired(t *testing.T) {
	wantOnly(t, CheckSkillDescription("# no frontmatter\n", "demo", ""), "skill-frontmatter")
}

func TestMissingDescription(t *testing.T) { wantOnly(t, gate(""), "skill-description-present") }

func TestNameDiffersFromDirectory(t *testing.T) {
	wantOnly(t, CheckSkillDescription(skillMarkdown(good, "other"), "demo", ""), "skill-frontmatter")
}

func TestBlockScalar(t *testing.T) {
	text := "---\nname: demo\ndescription: >\n  " + good + "\n---\n"
	wantOnly(t, CheckSkillDescription(text, "demo", ""), "skill-description-one-line")
}

func TestUnquotedColon(t *testing.T) {
	wantRule(t, gate("Scrape pages: use when the user asks to scrape a URL, crawl a site, or extract page content."), "skill-description-yaml")
}

func TestUnclosedQuote(t *testing.T) {
	wantRule(t, gate(`"Scrape pages; use when the user asks to scrape a URL, crawl a site, or extract page content.`), "skill-description-yaml")
}

func TestTooShort(t *testing.T) {
	wantRule(t, gate("Scrape pages for users."), "skill-description-length")
}

func TestTooLong(t *testing.T) {
	findings := gate("Scrape pages; use when the user asks to scrape a URL, crawl a site, or extract " + strings.Repeat("content ", 150))
	for _, f := range findings {
		if f.RuleID == "skill-description-length" && strings.Contains(f.Claim, "longer than 1024") {
			return
		}
	}
	t.Fatal(describe(findings))
}

func TestOver300Warns(t *testing.T) {
	findings := gate("Scrape web pages into markdown; use when the user asks to scrape a URL, crawl a site, or extract content. " + strings.Repeat("Pages include blogs, docs, and news sites. ", 8))
	if len(errorRules(findings)) != 0 || !has(findings, "skill-description-length", "warning", "") {
		t.Fatal(describe(findings))
	}
}

func rejects(t *testing.T, ruleID string, texts ...string) {
	t.Helper()
	for _, text := range texts {
		if !slices.Contains(errorRules(gate(text)), ruleID) {
			t.Errorf("%s not raised for %q", ruleID, text)
		}
	}
}

func TestBadOpenings(t *testing.T) {
	rejects(t, "skill-description-opening",
		"Use this tool when you need to scrape, crawl, or extract content from sites.",
		"This tool scrapes pages; use when the user asks to scrape, crawl, or extract content.",
		"A scraper for websites; use when the user asks to scrape a URL, crawl a site, or extract content.",
		"The scraperight skill; use when the user asks to scrape a URL, crawl a site, or extract content.",
	)
}

func TestPlaceholderText(t *testing.T) {
	rejects(t, "skill-description-vague",
		"Scrape pages. TODO write trigger text; use when the user asks to scrape, crawl, or extract.",
		"Scrape pages for [site]; use when the user asks to scrape, crawl, or extract content.",
		"Scrape pages for <site>; use when the user asks to scrape, crawl, or extract content.",
		"Agent-plugins.org packaging for scraperight.",
		"Describe this tool here; use when the user asks to scrape, crawl, or extract content.",
	)
}

func TestFiller(t *testing.T) {
	rejects(t, "skill-description-vague",
		"Scrape pages and more; use when the user asks to scrape, crawl, or extract content.",
		"Scrape pages, crawl sites, etc; use when the user asks to scrape, crawl, or extract content.",
		"Helps with scraping websites; use when the user asks to scrape, crawl, or extract content.",
		"Scrape pages for various tasks; use when the user asks to scrape, crawl, or extract content.",
		"A general purpose scraper; use when the user asks to scrape, crawl, or extract content.",
	)
}

func TestNoTriggers(t *testing.T) {
	wantOnly(t, gate("Scrape web pages into clean markdown and structured data for downstream agents."), "skill-description-triggers")
}

func TestSingleTrigger(t *testing.T) {
	wantOnly(t, gate("Scrape web pages into markdown; use when the user asks to scrape a URL."), "skill-description-triggers")
}

func TestFindingsAreComplete(t *testing.T) {
	findings := gate("Use this.")
	if len(findings) == 0 {
		t.Fatal("expected findings")
	}
	for _, f := range findings {
		if f.RuleID == "" || f.Severity == "" || f.Claim == "" || f.Evidence == "" || f.Remediation == nil || *f.Remediation == "" {
			t.Fatalf("incomplete finding %+v", f)
		}
	}
}

func TestFrontmatterToleratesCRLF(t *testing.T) {
	parsed := ParseSkillFrontmatter("---\r\nname: demo\r\ndescription: Hello there world\r\n---\r\nbody")
	if !parsed.OK || parsed.Fields["name"] != "demo" || parsed.Fields["description"] != "Hello there world" {
		t.Fatalf("%+v", parsed)
	}
}

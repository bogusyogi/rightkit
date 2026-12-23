//go:build windows || linux || darwin

// What recall shows: lifecycle, scope and time.
package context_test

import (
	"slices"
	"strings"
	"testing"
)

func first(ids []string) string {
	if len(ids) == 0 {
		return ""
	}
	return ids[0]
}

func TestMemoryLifecyclePutGetRecallDeletePersistsAcrossProcessRestarts(t *testing.T) {
	c := newCortex(t)
	for _, note := range [][2]string{{"deploy", bodyDeploy}, {"billing", bodyBilling}, {"oncall", bodyOncall}} {
		out := c.ok(c.put(note[0], "global", note[1]))
		if !strings.Contains(out.stdout, "global/"+note[0]) {
			t.Fatal(out)
		}
	}

	// Every call below is a new process: durability, not in-memory state.
	got := c.ok(c.get("global/deploy"))
	if got.stdout != bodyDeploy {
		t.Fatalf("stored body must round-trip byte for byte: %q", got.stdout)
	}
	if ids := c.listed(); !slices.Equal(ids, []string{"global/billing", "global/deploy", "global/oncall"}) {
		t.Fatal(ids)
	}

	// Ranking: the note that matches the query wins.
	if ids := c.recall("canary build production release smoke", ""); first(ids) != "global/deploy" {
		t.Fatal(ids)
	}
	if ids := c.recall("invoice reconciliation finance Friday", ""); first(ids) != "global/billing" {
		t.Fatal(ids)
	}
	if ids := c.recall("pager incident acknowledges on-call rotation", ""); !slices.Contains(ids, "global/oncall") {
		t.Fatal(ids)
	}

	// Upsert replaces content under the same id without duplicating it.
	c.ok(c.put("billing", "global", "Invoice reconciliation moved to Mondays."))
	if got := c.get("global/billing"); got.stdout != "Invoice reconciliation moved to Mondays." {
		t.Fatal(got)
	}
	if ids := c.listed(); len(ids) != 3 {
		t.Fatal(ids)
	}

	// Delete removes it from get, list and recall.
	c.ok(c.run("delete", "global/oncall"))
	if got := c.get("global/oncall"); got.code == exitOK {
		t.Fatal(got)
	}
	if ids := c.listed(); slices.Contains(ids, "global/oncall") {
		t.Fatal(ids)
	}
	if ids := c.recall("pager incident acknowledges rotation", ""); slices.Contains(ids, "global/oncall") {
		t.Fatal(ids)
	}
}

func TestScopeChainSeesSelfAncestorsAndGlobalButNeverSiblings(t *testing.T) {
	c := newCortex(t)
	c.ok(c.put("rule-global", "global", "Always sign commits with the release key vault."))
	c.ok(c.put("rule-parent", "D--Proj", "Parent workspace convention: sign commits using the parent keyring."))
	c.ok(c.put("rule-alpha", "D--Proj-alpha", "Alpha service convention: sign commits through the alpha keyring."))
	c.ok(c.put("rule-beta", "D--Proj-beta", "Beta service convention: sign commits through the beta keyring."))

	seen := c.recall("sign commits keyring convention", "D--Proj-alpha")
	for _, expected := range []string{"D--Proj-alpha/rule-alpha", "D--Proj/rule-parent", "global/rule-global"} {
		if !slices.Contains(seen, expected) {
			t.Errorf("%s missing from %v", expected, seen)
		}
	}
	holds := func(ids []string, part string) bool {
		return slices.ContainsFunc(ids, func(id string) bool { return strings.Contains(id, part) })
	}
	if holds(seen, "rule-beta") {
		t.Fatalf("sibling scope leaked: %v", seen)
	}

	// Listing by scope is also exact.
	if ids := c.listedOn(c.db, "--scope", "D--Proj-beta"); !slices.Equal(ids, []string{"D--Proj-beta/rule-beta"}) {
		t.Fatal(ids)
	}

	// Hand-typed single-token scopes are refused instead of silently forking the corpus.
	if forked := c.put("typo", "heardright", "should never be written"); forked.code == exitOK {
		t.Fatal(forked)
	}
	if ids := c.listed(); holds(ids, "typo") {
		t.Fatal(ids)
	}
}

func TestTemporalValidityExpiryAndSupersessionGovernRecall(t *testing.T) {
	c := newCortex(t)
	c.ok(c.put("freeze-old", "global", "Release freeze window is Thursday afternoon for the quarterly launch."))
	c.ok(c.put("stale-fact", "global", "Quarterly launch rehearsal location is the Berlin office annex."))

	// Supersession: the replacement wins and the superseded row is excluded.
	c.ok(c.put("freeze-new", "global", "Release freeze window is now Wednesday evening for the quarterly launch.",
		"--supersedes", "global/freeze-old"))
	hits := c.recall("release freeze window quarterly launch", "")
	if !slices.Contains(hits, "global/freeze-new") {
		t.Fatal(hits)
	}
	if slices.Contains(hits, "global/freeze-old") {
		t.Fatalf("superseded row must not be recalled: %v", hits)
	}

	// Expiry: a memory that expired long ago is excluded, but available for explicit audit.
	c.ok(c.put("expired", "global", "Temporary override: the quarterly launch uses the Lisbon rehearsal room.",
		"--expires-at-ms", "1000"))
	if ids := c.recall("temporary override Lisbon rehearsal", ""); slices.Contains(ids, "global/expired") {
		t.Fatal(ids)
	}
	ids := c.recall("temporary override Lisbon rehearsal", "", "--include-expired", "--as-of-ms", "500")
	if !slices.Contains(ids, "global/expired") {
		t.Fatal(ids)
	}
}

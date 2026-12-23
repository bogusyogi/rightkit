//go:build windows || linux || darwin

// What a pull's answer must be: delivered, empty, or refused.
package context_test

import (
	"fmt"
	"math"
	"strings"
	"testing"
	"unicode/utf8"

	"github.com/bogusyogi/rightkit/qa/go/e2e"
)

// The tokenizer release the workspace locks; its vocabulary file is digest-checked by CountO200k.
const tiktokenVersion = "0.12.1"

// countTokens recounts with a counter independent of the program under test.
func countTokens(t testing.TB, text string) uint64 {
	t.Helper()
	n, err := e2e.CountO200k(text, tiktokenVersion)
	if err != nil {
		t.Fatalf("recount: %v", err)
	}
	return uint64(n)
}

// unsigned is the JSON number at the path when it is a whole number of zero or more.
func unsigned(value any, path ...any) (uint64, bool) {
	f, ok := at(value, path...).(float64)
	if !ok || f < 0 || f != math.Trunc(f) {
		return 0, false
	}
	return uint64(f), true
}

func completeLine(text string) bool {
	return utf8.ValidString(text) && !strings.ContainsRune(text, utf8.RuneError) && strings.HasSuffix(text, "\n")
}

// forbidden is a memory that must not reach the consumer: what it is, its id and a marker.
type forbidden struct{ what, id, marker string }

// checkPullDelivers: exit 0, the pushed Cortex memory among the packet sources (so a rule file
// cannot mask a broken Cortex read), its exact body in the context, none of the forbidden memories,
// and the declared budget met by the complete response, recounted here.
func checkPullDelivers(t testing.TB, step string, pull called, pushed map[string]any, banned []forbidden) {
	t.Helper()
	if pull.code != exitOK {
		t.Fatalf("%s: %s", step, pull)
	}
	doc := object(t, pull.stdout, pull)
	if str(doc, "schema") != "membrane.context.pull.v1" {
		t.Fatalf("%s: schema: %s", step, pull)
	}
	context := str(doc, "context")
	hint := ""
	if str(doc, "detail") == "no memory store yet" {
		hint = " (pull found no memory store: it does not read the store push wrote)"
	}
	if !strings.Contains(context, g01Rule) {
		t.Fatalf("%s: delivered context does not contain the exact pushed body%s: %s", step, hint, pull)
	}
	if reason := str(doc, "reason"); reason == "" || reason == "empty" || reason == "membrane_no_matches" {
		t.Fatalf("%s: reason %q says no context was found: %s", step, reason, pull)
	}
	detail := doc["detail"]
	sources, ok := at(detail, "sources").([]any)
	if !ok || len(sources) == 0 {
		t.Fatalf("%s: detail.sources is not a filled array: %s", step, pull)
	}
	for _, source := range sources {
		for _, field := range []string{"id", "sourceRef", "sourceHash", "trustClass", "instructionPolicy"} {
			if str(source, field) == "" {
				t.Fatalf("%s: detail.sources[].%s missing: %s", step, field, pull)
			}
		}
	}
	delivers := func(id string) bool {
		for _, source := range sources {
			if strings.Contains(str(source, "id"), id) {
				return true
			}
		}
		return false
	}
	// The Cortex candidate id is `memory:role:<memory id>`.
	pushedID := str(pushed, "id")
	if pushedID == "" || !delivers(pushedID) {
		t.Fatalf("%s: no detail.sources[].id carries the pushed memory id %q: %s", step, pushedID, pull)
	}
	for _, f := range banned {
		if f.id == "" || delivers(f.id) {
			t.Fatalf("%s: the %s memory %q was delivered as a source (or has no id): %s", step, f.what, f.id, pull)
		}
		if strings.Contains(context, f.marker) {
			t.Fatalf("%s: the %s memory's text (%q) was delivered: %s", step, f.what, f.marker, pull)
		}
	}
	if _, ok := at(detail, "omissions").([]any); !ok {
		t.Fatalf("%s: detail.omissions is not an array: %s", step, pull)
	}
	if str(detail, "budgetPolicy") != "configured_cap" {
		t.Fatalf("%s: budgetPolicy: %s", step, pull)
	}
	delivered := at(detail, "deliveredResponse")
	if str(delivered, "estimatorBasis") != "o200k_base/1" {
		t.Fatalf("%s: detail.deliveredResponse missing or on another estimator: %s", step, pull)
	}
	if str(delivered, "mode") != "json" {
		t.Fatalf("%s: deliveredResponse.mode: %s", step, pull)
	}
	// The exact bytes written to stdout bound the budget, and the reported accounting equals them.
	if !completeLine(pull.stdout) {
		t.Fatalf("%s: stdout is not one complete UTF-8 line: %s", step, pull)
	}
	whole := countTokens(t, pull.stdout)
	if whole < 1 || whole > g01Budget {
		t.Fatalf("%s: the complete response is %d tokens against the declared %d: %s", step, whole, g01Budget, pull)
	}
	if n, ok := unsigned(delivered, "wholeResponseTokens"); !ok || n != whole {
		t.Fatalf("%s: wholeResponseTokens differs from the recount %d: %s", step, whole, pull)
	}
	if n, ok := unsigned(delivered, "wholeResponseBytes"); !ok || n != uint64(len(pull.stdout)) {
		t.Fatalf("%s: wholeResponseBytes differs from the bytes written: %s", step, pull)
	}
	if at(delivered, "fitsBudget") != true {
		t.Fatalf("%s: fitsBudget: %s", step, pull)
	}
	contextTokens := countTokens(t, context)
	if n, ok := unsigned(delivered, "contextTokens"); !ok || n != contextTokens {
		t.Fatalf("%s: contextTokens differs from the recount %d: %s", step, contextTokens, pull)
	}
	packet, _ := unsigned(delivered, "packetTokens")
	if packet < contextTokens {
		t.Fatalf("%s: packetTokens %d missing or below contextTokens %d: %s", step, packet, contextTokens, pull)
	}
	for _, field := range []string{"scope", "selectedBy"} {
		if str(delivered, field) != "whole_response" {
			t.Fatalf("%s: deliveredResponse.%s: %s", step, field, pull)
		}
	}
	// The prompt's words are not all in the rule, so the full-text query finds nothing and the
	// receipt must say the registry scan answered an explicit pull.
	recall := at(detail, "cortexRecall")
	if at(recall, "explicitPull") != true {
		t.Fatalf("%s: detail.cortexRecall missing: %s", step, pull)
	}
	if !strings.HasPrefix(str(recall, "lexicalMode"), "scan_fallback:") {
		t.Fatalf("%s: the receipt does not report the scan fallback that answered: %s", step, pull)
	}
}

// checkEmptyAnswer: an answer without context is held to the budget as a complete response too.
func checkEmptyAnswer(t testing.TB, step string, pull called, reason, detail string, budget uint64) map[string]any {
	t.Helper()
	if pull.code != exitOK {
		t.Fatalf("%s: %s", step, pull)
	}
	doc := object(t, pull.stdout, pull)
	if str(doc, "schema") != "membrane.context.pull.v1" {
		t.Fatalf("%s: schema: %s", step, pull)
	}
	if doc["context"] != nil {
		t.Fatalf("%s: context was delivered: %s", step, pull)
	}
	if str(doc, "reason") != reason {
		t.Fatalf("%s: reason is not %q: %s", step, reason, pull)
	}
	if detail != "" && str(doc, "detail") != detail {
		t.Fatalf("%s: detail is not %q: %s", step, detail, pull)
	}
	if !completeLine(pull.stdout) {
		t.Fatalf("%s: stdout is not one complete UTF-8 line: %s", step, pull)
	}
	whole := countTokens(t, pull.stdout)
	if whole < 1 || whole > budget {
		t.Fatalf("%s: the complete response is %d tokens against the declared %d: %s", step, whole, budget, pull)
	}
	// An empty answer selects nothing and need not account for itself; if it does, truthfully.
	if accounted, ok := at(doc, "detail", "deliveredResponse").(map[string]any); ok {
		if n, ok := unsigned(accounted, "wholeResponseTokens"); !ok || n != whole {
			t.Fatalf("%s: wholeResponseTokens differs from the recount %d: %s", step, whole, pull)
		}
		if n, ok := unsigned(accounted, "wholeResponseBytes"); !ok || n != uint64(len(pull.stdout)) {
			t.Fatalf("%s: wholeResponseBytes differs from the bytes written: %s", step, pull)
		}
	}
	return doc
}

// checkBudgetRefused: nothing on stdout, and a typed reason naming the mode and the budget.
func checkBudgetRefused(t testing.TB, step string, pull called, mode string, declared int) {
	t.Helper()
	if pull.code != exitNotAvailable {
		t.Fatalf("%s: an answer larger than the declared budget must be a typed refusal: %s", step, pull)
	}
	if pull.stdout != "" {
		t.Fatalf("%s: a document was delivered under a %d-token budget: %s", step, declared, pull)
	}
	prefix := "membrane: request_time_selection_refused:budget_insufficient:complete " + mode + " response "
	suffix := fmt.Sprintf(" tokens exceeds declared %d", declared)
	for _, line := range strings.Split(pull.stderr, "\n") {
		line = strings.TrimSuffix(line, "\r")
		if strings.HasPrefix(line, prefix) && strings.HasSuffix(line, suffix) {
			return
		}
	}
	t.Fatalf("%s: the refusal does not name the complete %s response and the budget: %s", step, mode, pull)
}

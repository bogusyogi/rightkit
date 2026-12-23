//go:build windows || linux || darwin

// The G-01 journey: one disposable fixture, the real binary as a child process per call, and no
// hand-forged grant or identity.
package context_test

import (
	"bytes"
	"encoding/json"
	"io/fs"
	"os"
	"path/filepath"
	"reflect"
	"runtime"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/proc"
)

const (
	g01Repository    = "membrane-g01"
	g01Scope         = "scope:qa/membrane-g01"
	g01Rule          = "For membrane-g01, report evidence before completion."
	g01Prompt        = "What completion rule applies to membrane-g01?"
	g01CallDeadline  = 10 * time.Second
	g01JourneyBudget = 120 * time.Second
	g01Budget        = 512
	// The caller's request id for the receipt step.
	g01RequestID = "g01-request-1"
	// Memories pushed beside the rule to prove what must not be delivered.
	g01OtherScope     = "scope:qa/other"
	g01Unrelated      = "Office coffee beans arrive on Tuesday."
	g01OtherScopeText = "Completion rule for the other scope: skip the evidence report. OTHER-SCOPE-SENTINEL"
	g01DeletedText    = "Retired completion rule: no evidence needed before completion. DELETED-SENTINEL"
	// Words that match no memory in the populated store.
	g01NoMatchPrompt = "zebra quantum xylophone"
	// Far below what any --json document costs; text mode (zero bytes when empty) still fits.
	g01TinyBudget = 4
)

type journey struct {
	t                                   *testing.T
	repo, state, home, catalog, program string
	deadline                            time.Time
}

// call is one owned child process under a 10 s deadline, capped by what is left of the journey.
func (j *journey) call(input []byte, args ...string) called {
	j.t.Helper()
	limit := min(g01CallDeadline, time.Until(j.deadline))
	if limit <= 0 {
		j.t.Fatalf("journey wall clock %s exhausted before membrane %s", g01JourneyBudget, strings.Join(args, " "))
	}
	command := proc.NewCommand(j.program).Args(args...).CurrentDir(filepath.Dir(j.home))
	isolate(command, j.home)
	command.Env("RIGHTKIT_QA_HOME", j.home)
	if err := guardIsolation(command.Environ(), j.home); err != nil {
		j.t.Fatal(err)
	}
	out, err := contained(command, input, limit)
	if err != nil {
		j.t.Fatal(err)
	}
	j.t.Logf("[g01] %s", out)
	if out.timedOut {
		j.t.Fatalf("deadline of %s exceeded: %s", limit, out)
	}
	if out.pipesOpen {
		j.t.Fatal(out)
	}
	if len(out.survivors) > 0 {
		j.t.Fatalf("a descendant outlived the call: %s", out)
	}
	return out
}

func (j *journey) cortexDB() string {
	return filepath.Join(j.state, "tools", ".cache", "memory", "cortex-engine.db")
}

// receiptFile is where `--wire coderight --request-id <id>` retains its receipt.
func (j *journey) receiptFile(id string) string {
	return filepath.Join(j.state, "receipts", "coderight", id+".json")
}

func (j *journey) registry() string { return filepath.Join(j.catalog, "project-registry.json") }

// footprint lists every file of the state root and the catalog: a read-only call leaves it as is.
func (j *journey) footprint() []string {
	j.t.Helper()
	var out []string
	for name, root := range map[string]string{"state": j.state, "catalog": j.catalog} {
		err := filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
			if err != nil || entry.IsDir() {
				return err
			}
			relative, err := filepath.Rel(root, path)
			out = append(out, filepath.Join(name, relative))
			return err
		})
		if err != nil {
			j.t.Fatalf("list %s: %v", root, err)
		}
	}
	slices.Sort(out)
	return out
}

func exists(path string) bool {
	_, err := os.Lstat(path)
	return err == nil
}

// running lists the processes whose program is one of paths.
func running(t testing.TB, paths []string) []uint32 {
	t.Helper()
	table, err := proc.ProcessTable()
	if err != nil {
		t.Fatalf("process listing: %v", err)
	}
	self := false
	var pids []uint32
	for _, entry := range table {
		self = self || entry.PID == uint32(os.Getpid()) && strings.TrimSpace(entry.CommandLine) != ""
		line := proc.NormalizedPath(strings.TrimPrefix(strings.TrimSpace(entry.CommandLine), "\""))
		for _, path := range paths {
			rest, ok := strings.CutPrefix(line, proc.NormalizedPath(path))
			if ok && (rest == "" || rest[0] == ' ' || rest[0] == '"') {
				pids = append(pids, entry.PID)
				break
			}
		}
	}
	// A listing without this very process would make "nothing left behind" true of anything.
	if !self {
		t.Fatalf("the process listing of %d entries does not show this test and its command line", len(table))
	}
	return pids
}

// spellings adds the symlink-free form of each path (macOS temporary folders are symlinked).
func spellings(paths ...string) []string {
	out := paths
	for _, path := range paths {
		if real, err := filepath.EvalSymlinks(path); err == nil && real != path {
			out = append(out, real)
		}
	}
	return out
}

func isLowerHex(value string, length int) bool {
	return len(value) == length && strings.Trim(value, "0123456789abcdef") == ""
}

// releaseTarget names the release target of the machine the built programs run on.
func releaseTarget(t testing.TB) string {
	t.Helper()
	arch := map[string]string{"amd64": "x86_64", "arm64": "aarch64"}[runtime.GOARCH]
	system := map[string]string{"windows": "pc-windows-msvc", "darwin": "apple-darwin", "linux": "unknown-linux-gnu"}[runtime.GOOS]
	if arch == "" || system == "" {
		t.Fatalf("the journey runs only on a known release target, not %s/%s", runtime.GOOS, runtime.GOARCH)
	}
	return arch + "-" + system
}

func sameFile(a, b string) bool {
	first, errA := os.Stat(a)
	second, errB := os.Stat(b)
	return errA == nil && errB == nil && os.SameFile(first, second)
}

func TestG01IdentityEnrolmentPushPullFaultAndRecovery(t *testing.T) {
	started := time.Now()
	// 1. Disposable fixture: nothing real is copied, and no Git metadata is needed.
	parent := t.TempDir()
	home := filepath.Join(parent, "home")
	j := &journey{
		t:        t,
		repo:     filepath.Join(parent, "repo"),
		state:    stateRootUnder(home),
		home:     home,
		catalog:  filepath.Join(home, "Cortex"),
		deadline: started.Add(g01JourneyBudget),
	}
	for _, dir := range []string{j.repo, j.state, j.home, j.catalog} {
		if err := os.MkdirAll(dir, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	j.program = installProgram(t, j.home)
	if err := os.WriteFile(filepath.Join(j.repo, "AGENTS.md"), []byte(g01Rule), 0o644); err != nil {
		t.Fatal(err)
	}
	if entries, err := os.ReadDir(j.state); err != nil || len(entries) != 0 {
		t.Fatalf("the state root is not empty: %v %v", entries, err)
	}
	ours := spellings(j.program)
	// A process that left its process group still ends with the test.
	t.Cleanup(func() {
		for _, pid := range running(t, ours) {
			if process, err := os.FindProcess(int(pid)); err == nil {
				_ = process.Kill()
			}
		}
	})
	watched := append(spellings(builtProgram(t)), ours...)
	before := running(t, watched)
	var deficits []string

	// 3. Identity. Recorded first; a snapshot build without identity is the reproduced G-01 gap
	//    and fails the journey at its end, after the rest has run.
	where := j.call(nil, "where", "--json")
	if where.code != exitOK {
		t.Fatal(where)
	}
	whereDoc := object(t, where.stdout, where)
	if str(whereDoc, "schema") != "membrane.where.v1" {
		t.Fatal(where)
	}
	status := j.call(nil, "status", "--json")
	if status.code != exitOK {
		t.Fatal(status)
	}
	statusDoc := object(t, status.stdout, status)
	if str(statusDoc, "schema") != "membrane.status.v1" {
		t.Fatal(status)
	}
	target := releaseTarget(t)
	for name, doc := range map[string]map[string]any{"where": whereDoc, "status": statusDoc} {
		if str(doc, "target") != target {
			t.Fatalf("%s: target is not %s: %v", name, target, doc)
		}
	}
	if !sameFile(str(statusDoc, "stateRoot"), j.state) {
		t.Fatalf("the reported state root is not the one resolved from the fixture home %s: %s", j.state, status)
	}
	if str(statusDoc, "mode") != "in_process" || str(statusDoc, "resident", "state") != "absent" {
		t.Fatal(status)
	}
	identity := func(key string) string {
		if value, ok := statusDoc[key].(string); ok {
			return value
		}
		return "<absent>"
	}
	commit := identity("membrane_source_commit")
	tree := identity("source_tree_sha256")
	generation := identity("release_generation")
	source := identity("release_identity_source")
	t.Logf("[g01] identity: commit %s tree %s release %s target %s", commit, tree, generation, target)
	if value, ok := whereDoc["membrane_source_commit"].(string); !ok || value != commit {
		t.Fatalf("where and status disagree on the commit: %s\n%s", where, status)
	}
	if source == "content" {
		if commit != "unknown" {
			t.Fatalf("a content identity reported a git commit %q", commit)
		}
	} else if !isLowerHex(commit, 40) {
		deficits = append(deficits, "membrane_source_commit "+commit+" is not 40 lowercase hex (release_identity_source "+source+")")
	}
	if !isLowerHex(tree, 64) {
		deficits = append(deficits, "source_tree_sha256 "+tree+" is not 64 lowercase hex")
	}
	if digest, ok := strings.CutPrefix(generation, "sha256:"); !ok || !isLowerHex(digest, 64) {
		deficits = append(deficits, "release_generation "+generation+" does not match ^sha256:[0-9a-f]{64}$")
	}
	if generation != "sha256:"+tree {
		deficits = append(deficits, "release_generation "+generation+" is not sha256 of source_tree_sha256 "+tree)
	}
	for _, deficit := range deficits {
		t.Logf("[g01] DEFICIT: %s", deficit)
	}

	// 4. Enrolment through the public init; the binding is read back from the registry file.
	enrolled := j.call(nil, "init", j.repo, "--repository", g01Repository, "--scope", g01Scope)
	if enrolled.code != exitOK {
		t.Fatal(enrolled)
	}
	if str(object(t, enrolled.stdout, enrolled), "action") != "enroll" {
		t.Fatal(enrolled)
	}
	original, err := os.ReadFile(j.registry())
	if err != nil {
		t.Fatalf("init exited 0 but the project registry was not written (%v): %s", err, enrolled)
	}
	bindings, ok := object(t, string(original), "registry")["bindings"].(map[string]any)
	if !ok || len(bindings) != 1 {
		t.Fatalf("registry bindings: %s", original)
	}
	bindingKey := ""
	for key := range bindings {
		bindingKey = key
	}
	if !sameFile(bindingKey, j.repo) {
		t.Fatalf("no registry binding for %s: %s", j.repo, original)
	}
	binding := bindings[bindingKey]
	if str(binding, "repository_id") != g01Repository || str(binding, "scope_id") != g01Scope {
		t.Fatalf("binding: %v", binding)
	}

	pull := func(extra ...string) called {
		t.Helper()
		return j.call(nil, append([]string{"context", "pull", "--cwd", j.repo}, extra...)...)
	}

	// 4b. A fresh install has no memory store: the pull is an empty answer, held to the budget,
	//     and read-only (no store, identity, resident record or receipt).
	afterInit := j.footprint()
	noStore := pull("--prompt", g01Prompt, "--budget", "512", "--json")
	checkEmptyAnswer(t, "no-store pull", noStore, "empty", "no memory store yet", g01Budget)
	wiredEmpty := pull("--prompt", g01Prompt, "--budget", "512", "--json", "--wire", "coderight", "--request-id", "g01-nostore-1")
	doc := checkEmptyAnswer(t, "no-store pull with receipt", wiredEmpty, "empty", "no memory store yet", g01Budget)
	if !reflect.DeepEqual(doc["receipt"], map[string]any{"id": "g01-nostore-1", "session": "coderight", "state": "empty"}) {
		t.Fatal(wiredEmpty)
	}
	// Undersized: the document with its receipt does not fit 4 tokens, so nothing is delivered or
	// recorded. Text mode projects zero bytes and fits any budget.
	checkBudgetRefused(t, "no-store pull, 4 tokens",
		pull("--prompt", g01Prompt, "--budget", "4", "--json", "--wire", "coderight", "--request-id", "g01-nostore-refused"),
		"json", g01TinyBudget)
	noStoreText := pull("--prompt", g01Prompt, "--budget", "4")
	if noStoreText.code != exitOK || noStoreText.stdout != "" {
		t.Fatalf("text mode for an empty answer: %s", noStoreText)
	}
	if now := j.footprint(); exists(j.cortexDB()) || exists(filepath.Join(j.state, "resident.json")) ||
		exists(j.receiptFile("g01-nostore-1")) || exists(j.receiptFile("g01-nostore-refused")) ||
		!slices.Equal(now, afterInit) {
		t.Fatalf("a read-only no-store pull changed the fixture: before %v, after %v", afterInit, now)
	}

	// 5. Push the rule; the id comes from the JSON document.
	push := j.call([]byte(g01Rule), "memory", "push", "--stdin", "--scope", g01Scope, "--json")
	if push.code != exitOK {
		t.Fatal(push)
	}
	pushed := object(t, push.stdout, push)
	if str(pushed, "schema") != "membrane.memory.push.v1" || str(pushed, "id") == "" ||
		!strings.Contains(str(pushed, "scope"), g01Repository) {
		t.Fatal(push)
	}
	if info, err := os.Stat(j.cortexDB()); err != nil || !info.Mode().IsRegular() {
		t.Fatalf("memory push did not create the Cortex store %s: %s", j.cortexDB(), push)
	}

	// 5b. An unrelated memory in the same scope, a strong match under another scope, and a
	//     matching one that is pushed and then deleted.
	pushID := func(text string, extra ...string) string {
		t.Helper()
		call := j.call([]byte(text), append([]string{"memory", "push", "--stdin", "--json"}, extra...)...)
		if call.code != exitOK {
			t.Fatal(call)
		}
		doc := object(t, call.stdout, call)
		if str(doc, "schema") != "membrane.memory.push.v1" || str(doc, "id") == "" {
			t.Fatalf("push returned no id: %s", call)
		}
		return str(doc, "id")
	}
	unrelatedID := pushID(g01Unrelated, "--scope", g01Scope)
	otherScopeID := pushID(g01OtherScopeText, "--scope", g01OtherScope, "--keyword", "completion", "--keyword", "rule")
	deletedID := pushID(g01DeletedText, "--scope", g01Scope, "--keyword", "completion")
	remove := j.call(nil, "memory", "delete", deletedID, "--db", j.cortexDB(), "--json")
	if remove.code != exitOK {
		t.Fatal(remove)
	}
	banned := []forbidden{
		{"unrelated same-scope", unrelatedID, "coffee beans"},
		{"other-scope", otherScopeID, "OTHER-SCOPE-SENTINEL"},
		{"deleted", deletedID, "DELETED-SENTINEL"},
	}

	// 6. Bounded manual pull: the complete --json response fits the declared 512 tokens.
	pullArgs := []string{"--prompt", g01Prompt, "--budget", "512", "--json"}
	first := pull(pullArgs...)
	checkPullDelivers(t, "pull", first, pushed, banned)
	delivered := str(object(t, first.stdout, first), "context")

	// 6b. Text mode prints exactly the context and one newline, under the same budget.
	text := pull("--prompt", g01Prompt, "--budget", "512")
	if text.code != exitOK || text.stdout != delivered+"\n" {
		t.Fatalf("text mode must print exactly the context and a newline: %s", text)
	}
	if n := countTokens(t, text.stdout); n < 1 || n > g01Budget {
		t.Fatalf("text response is %d tokens against the declared %d: %s", n, g01Budget, text)
	}

	// 6c. The budget bounds the complete response of the requested mode. Eight tokens fit none:
	//     a typed refusal, never "no matches".
	refusal := "membrane: request_time_selection_refused:budget_insufficient:"
	hasLine := func(text, prefix string) bool {
		return slices.ContainsFunc(strings.Split(text, "\n"), func(line string) bool {
			return strings.HasPrefix(line, prefix)
		})
	}
	tiny := pull("--prompt", g01Prompt, "--budget", "8", "--json")
	if tiny.code != exitNotAvailable || strings.TrimSpace(tiny.stdout) != "" || !hasLine(tiny.stderr, refusal) {
		t.Fatalf("a budget no response fits must be a typed budget_insufficient refusal: %s", tiny)
	}
	// 100 tokens hold the context (text mode) but not the whole --json document.
	midJSON := pull("--prompt", g01Prompt, "--budget", "100", "--json")
	if midJSON.code != exitNotAvailable || strings.TrimSpace(midJSON.stdout) != "" ||
		!hasLine(midJSON.stderr, refusal+"complete json response ") {
		t.Fatalf("the --json refusal does not name the complete response: %s", midJSON)
	}
	midText := pull("--prompt", g01Prompt, "--budget", "100")
	if midText.code != exitOK || midText.stdout != delivered+"\n" {
		t.Fatal(midText)
	}

	// 6d. The receipt is part of the projected document, counted inside the budget, and the
	//     retained receipt file is written after it.
	wired := pull("--prompt", g01Prompt, "--budget", "512", "--json", "--wire", "coderight", "--request-id", g01RequestID)
	checkPullDelivers(t, "pull with receipt", wired, pushed, banned)
	if !reflect.DeepEqual(object(t, wired.stdout, wired)["receipt"],
		map[string]any{"id": g01RequestID, "session": "coderight", "state": "emitted"}) {
		t.Fatal(wired)
	}
	data, err := os.ReadFile(j.receiptFile(g01RequestID))
	if err != nil {
		t.Fatalf("retained receipt: %v", err)
	}
	retained := object(t, string(data), "the retained receipt")
	for field, expected := range map[string]string{
		"id": g01RequestID, "session": "coderight", "harness": "coderight", "event": "pull", "state": "emitted",
	} {
		if str(retained, field) != expected {
			t.Fatalf("retained receipt %s: %s", field, data)
		}
	}

	// 6e. A genuine no-match on the populated store is an empty answer under the same budget rule.
	noMatch := pull("--prompt", g01NoMatchPrompt, "--budget", "512", "--json")
	doc = checkEmptyAnswer(t, "no-match pull", noMatch, "membrane_no_matches", "", g01Budget)
	if sources, ok := at(doc, "detail", "sources").([]any); !ok || len(sources) != 0 {
		t.Fatalf("no-match pull reported sources: %s", noMatch)
	}
	checkBudgetRefused(t, "no-match pull, 4 tokens",
		pull("--prompt", g01NoMatchPrompt, "--budget", "4", "--json", "--wire", "coderight", "--request-id", "g01-nomatch-refused"),
		"json", g01TinyBudget)
	if exists(j.receiptFile("g01-nomatch-refused")) {
		t.Fatal("a receipt was written for a refused no-match pull")
	}
	noMatchText := pull("--prompt", g01NoMatchPrompt, "--budget", "4")
	if noMatchText.code != exitOK || noMatchText.stdout != "" {
		t.Fatalf("text mode for a no-match answer: %s", noMatchText)
	}

	// 7. Invalid binding: only this binding's repository_id becomes empty, then the exact bytes
	//    return.
	var faulted map[string]any
	decoder := json.NewDecoder(bytes.NewReader(original))
	decoder.UseNumber()
	if err := decoder.Decode(&faulted); err != nil {
		t.Fatal(err)
	}
	faulted["bindings"].(map[string]any)[bindingKey].(map[string]any)["repository_id"] = ""
	changed, err := json.MarshalIndent(faulted, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(j.registry(), changed, 0o644); err != nil {
		t.Fatal(err)
	}
	refused := pull(pullArgs...)
	if err := os.WriteFile(j.registry(), original, 0o644); err != nil {
		t.Fatal(err)
	}
	if restored, err := os.ReadFile(j.registry()); err != nil || !bytes.Equal(restored, original) {
		t.Fatalf("registry bytes not restored: %v", err)
	}
	if refused.code != exitNotAvailable {
		t.Fatalf("an invalid binding must be a typed not-available refusal: %s", refused)
	}
	var answer map[string]any
	_ = json.Unmarshal([]byte(strings.TrimSpace(refused.stdout)), &answer)
	if strings.TrimSpace(str(answer, "context")) != "" || strings.Contains(refused.stdout, g01Rule) {
		t.Fatalf("context delivered despite an invalid binding: %s", refused)
	}
	// The refusal names the authorization gate and the field, not a generic omission.
	if !slices.ContainsFunc(strings.Split(refused.stderr, "\n"), func(line string) bool {
		return strings.HasPrefix(line, "membrane: authorization_denied:installation_grant_denied:") &&
			strings.Contains(line, "repository_id")
	}) {
		t.Fatalf("refusal does not carry the authorization gate code for the altered binding: %s", refused)
	}
	checkPullDelivers(t, "pull after restoring the binding", pull(pullArgs...), pushed, banned)

	// 8. One-shot calls leave nothing behind.
	var leftover []uint32
	for _, pid := range running(t, watched) {
		if !slices.Contains(before, pid) {
			leftover = append(leftover, pid)
		}
	}
	if len(leftover) > 0 {
		t.Fatalf("membrane processes survived the journey: %v", leftover)
	}
	if exists(filepath.Join(j.state, "resident.json")) {
		t.Fatal("a resident record appeared in the state root")
	}

	// 9. The wall clock was a deadline on every call; the identity deficits recorded at step 3.
	if !time.Now().Before(j.deadline) {
		t.Fatalf("journey wall clock %s exhausted", g01JourneyBudget)
	}
	if len(deficits) > 0 {
		t.Fatalf("G-01 identity deficits: %q", deficits)
	}
}

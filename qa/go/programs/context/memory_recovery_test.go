//go:build windows || linux || darwin

// Getting memories back: backups, damage, export, racing writers and session checkpoints.
package context_test

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/e2e"
)

func TestBackupRestorePreservesRecallAndRefusesTamperedEnvelopes(t *testing.T) {
	c := newCortex(t)
	notes := [][2]string{{"deploy", bodyDeploy}, {"billing", bodyBilling}, {"oncall", bodyOncall}}
	for _, note := range notes {
		c.ok(c.put(note[0], "global", note[1]))
	}
	backup := filepath.Join(c.dir, "cortex.backup.json")
	c.ok(c.run("backup", backup))
	if info, err := os.Stat(backup); err != nil || !info.Mode().IsRegular() {
		t.Fatalf("no backup file: %v", err)
	}

	// Restore into a brand-new store: same ids, same bytes, equivalent recall.
	fresh := filepath.Join(c.dir, "restored.db")
	c.ok(c.runOn(fresh, "restore", backup))
	for _, note := range notes {
		id := "global/" + note[0]
		for _, db := range []string{fresh, c.db} {
			if got := c.ok(c.runOn(db, "get", id)); got.stdout != note[1] {
				t.Fatalf("%s: %s", id, got)
			}
		}
	}
	const query = "canary build production release smoke"
	restored := c.recallOn(fresh, query, "5", "--arm", "lexical-only")
	original := c.recallOn(c.db, query, "5", "--arm", "lexical-only")
	if len(original) == 0 || !slices.Equal(restored, original) {
		t.Fatalf("restored recall %v, original %v", restored, original)
	}

	// A tampered envelope is refused and writes nothing.
	data, err := os.ReadFile(backup)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(data), "canary") {
		t.Fatal("backup should carry the memory body")
	}
	tampered := c.file("tampered.json", strings.ReplaceAll(string(data), "canary", "evil!!"))
	untouched := filepath.Join(c.dir, "untouched.db")
	if refused := c.runOn(untouched, "restore", tampered); refused.code == exitOK {
		t.Fatalf("tampered backup must be refused: %s", refused)
	}
	if listed := c.runOn(untouched, "list"); strings.Contains(listed.stdout, "global/") {
		t.Fatalf("refused restore must not partially apply: %s", listed)
	}
}

func TestCorruptDatabaseNeverPanicsAndBackupRecoversTheCorpus(t *testing.T) {
	c := newCortex(t)
	c.ok(c.put("deploy", "global", bodyDeploy))
	c.ok(c.put("billing", "global", bodyBilling))
	backup := filepath.Join(c.dir, "good.backup.json")
	c.ok(c.run("backup", backup))

	// Destroy the live database file.
	c.file("cortex.db", strings.Repeat("\xa5", 8192))
	listed := c.run("list")
	// 101 is a Rust panic; -1 is a process that did not exit by itself.
	if listed.code == 101 || listed.code < 0 || strings.Contains(listed.stderr, "panicked") {
		t.Fatalf("corruption must be a typed failure, not a panic: %s", listed)
	}

	// Recovery path: restore the sealed backup into a clean store and carry on working.
	recovered := filepath.Join(c.dir, "recovered.db")
	c.ok(c.runOn(recovered, "restore", backup))
	if got := c.runOn(recovered, "get", "global/deploy"); got.stdout != bodyDeploy {
		t.Fatal(got)
	}
	note := c.file("body-after-recovery.txt", "Post-recovery note: rotate the on-call pager after each incident review.")
	c.ok(c.runOn(recovered, "put", "after-recovery", "--scope", "global", "--file", note))
	want := []string{"global/after-recovery", "global/billing", "global/deploy"}
	if ids := c.listedOn(recovered); !slices.Equal(ids, want) {
		t.Fatal(ids)
	}
}

func TestMarkdownExportImportRoundTripsIntoANewStore(t *testing.T) {
	c := newCortex(t)
	c.ok(c.put("deploy", "global", bodyDeploy))
	c.ok(c.put("rule-alpha", "D--Proj-alpha", "Alpha service convention: sign commits through the alpha keyring."))
	export := filepath.Join(c.dir, "cortex-export")
	c.ok(c.run("export", export))
	if _, files := contents(t, export); files < 2 {
		t.Fatalf("the export holds %d files", files)
	}

	target := filepath.Join(c.dir, "imported.db")
	c.ok(c.runOn(target, "import", export))
	if ids := c.listedOn(target); !slices.Equal(ids, []string{"D--Proj-alpha/rule-alpha", "global/deploy"}) {
		t.Fatal(ids)
	}
	if got := c.runOn(target, "get", "global/deploy"); got.stdout != bodyDeploy {
		t.Fatal(got)
	}
}

func TestConcurrentWritersNeverLoseOrCorruptMemories(t *testing.T) {
	c := newCortex(t)
	// Initialise the schema once so racing processes only contend on writes.
	c.ok(c.put("seed", "global", "seed memory for schema initialisation"))

	const workers, items = 6, 3
	// The arguments are written first: only the program calls run side by side.
	var puts [workers][items][]string
	for worker := range workers {
		for item := range items {
			body := fmt.Sprintf("Concurrent note %d/%d about throughput tuning number %d%d.", worker, item, worker, item)
			puts[worker][item] = c.putArgs(fmt.Sprintf("w%d-n%d", worker, item), "global", body)
		}
	}
	var group sync.WaitGroup
	for worker := range workers {
		group.Add(1)
		go func() {
			defer group.Done()
			for _, args := range puts[worker] {
				for attempts := 1; ; attempts++ {
					out, err := c.exec(c.db, args...)
					if err != nil {
						t.Error(err)
						return
					}
					if out.code == exitOK {
						break
					}
					if attempts >= 20 {
						t.Errorf("writer kept failing: %s", out)
						return
					}
					time.Sleep(100 * time.Millisecond)
				}
			}
		}()
	}
	group.Wait()
	if t.Failed() {
		t.FailNow()
	}
	if ids := c.listed(); len(ids) != 1+workers*items {
		t.Fatal(ids)
	}
	for worker := range workers {
		for item := range items {
			got := c.ok(c.get(fmt.Sprintf("global/w%d-n%d", worker, item)))
			if !strings.Contains(got.stdout, fmt.Sprintf("note %d/%d", worker, item)) {
				t.Fatal(got)
			}
		}
	}
}

func TestSessionCheckpointRoundTripExpiresAndIsNotDurableMemory(t *testing.T) {
	c := newCortex(t)
	const markdown = "# Runbook\n\nResume exact lineage.\n"
	c.file("runbook.md", markdown)
	// The content hash is the SHA-256 of the document; a heading's anchor is sec:<slug>:<ordinal>.
	// A wrong value of either makes the load below report a source that is not ok.
	input, err := json.Marshal(map[string]any{
		"checkpointId":   "checkpoint/e2e/100",
		"installationId": "550e8400-e29b-41d4-a716-446655440000",
		"client":         "codex",
		"sessionId":      "e2e-session",
		"repositoryId":   "membrane",
		"worktreeRev":    "rev-1",
		"scopeId":        "membrane",
		"summary":        "Resume the e2e proof.",
		"goalSnapshot":   "finish proof",
		"taskSnapshot":   "load source-bound state",
		"createdAtMs":    100,
		"expiresAtMs":    200,
		"sourceRefs": []any{map[string]any{
			"sourceRef":           "doc://repo/worktree/runbook.md",
			"expectedContentHash": e2e.SHA256Hex([]byte(markdown)),
			"anchorId":            "sec:runbook:1",
			"label":               "runbook",
		}},
	})
	if err != nil {
		t.Fatal(err)
	}
	const id = "checkpoint/e2e/100"
	c.ok(c.run("checkpoint", "save", "--input", c.file("checkpoint.json", string(input))))

	loaded := c.ok(c.run("checkpoint", "load", id, "--as-of-ms", "150"))
	value := object(t, loaded.stdout, loaded)
	if str(value, "checkpoint", "goalSnapshot") != "finish proof" || str(value, "source_resolutions", 0, "status") != "ok" {
		t.Fatal(loaded)
	}

	// Past its expiry the checkpoint no longer loads.
	if late := c.run("checkpoint", "load", id, "--as-of-ms", "500"); late.code == exitOK {
		t.Fatal(late)
	}

	// Checkpoints are session state, never durable knowledge: the export of the durable notes holds a
	// note, which proves it holds bodies at all, and nothing of the checkpoint.
	const kept = "Rotate the runbook keys every quarter."
	c.ok(c.put("keep", "global", kept))
	export := filepath.Join(c.dir, "md")
	c.ok(c.run("export-md", export))
	all, _ := contents(t, export)
	if !strings.Contains(all, kept) {
		t.Fatalf("the export does not hold the note: %s", all)
	}
	for _, private := range []string{id, "finish proof", "Resume the e2e proof.", "load source-bound state"} {
		if strings.Contains(all, private) {
			t.Fatalf("a checkpoint is durable memory: the export holds %q", private)
		}
	}
}

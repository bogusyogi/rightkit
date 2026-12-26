import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { retainAfterPublish } from "./publish-retention.mjs";

const LIMITS = { maxReleases: 1, maxAgeDays: 14, maxBytes: 1024 ** 4 };
const KEEP = { releaseId: "fixture-1.1.0-aaaaaaaa" };
const OLD = "fixture-1.0.0-bbbbbbbb";

// A published release one behind the kept one: its state folder holds an R2 backup, its sealed folder the artifacts.
function layout(journalNames) {
  const root = realpathSync(mkdtempSync(path.join(os.tmpdir(), "right-b2-R-ret-")));
  const base = path.join(root, ".right-release");
  mkdirSync(path.join(base, "state", OLD, "win", "r2-abcdef"), { recursive: true });
  mkdirSync(path.join(base, "sealed", OLD), { recursive: true });
  writeFileSync(path.join(base, "state", OLD, "win", "r2-abcdef", "0"), "previous installer bytes");
  mkdirSync(path.join(base, "publication"), { recursive: true });
  if (journalNames) writeFileSync(path.join(base, "publication", "fixture-win-patch.json"), JSON.stringify({ schema: 1, releaseId: OLD, backup: "r2-abcdef" }));
  return { root, base };
}

test("a release named by a publication journal keeps its state and sealed folders through retention", () => {
  const { root, base } = layout(true);
  retainAfterPublish({ root, keep: KEEP, limits: LIMITS });
  assert.ok(existsSync(path.join(base, "state", OLD, "win", "r2-abcdef", "0")), "the backup the journal still needs is kept");
  assert.ok(existsSync(path.join(base, "sealed", OLD)), "the sealed folder of the same release is kept");
});

test("without a journal, retention removes the older release's folders", () => {
  const { root, base } = layout(false);
  retainAfterPublish({ root, keep: KEEP, limits: LIMITS });
  assert.ok(!existsSync(path.join(base, "state", OLD)));
  assert.ok(!existsSync(path.join(base, "sealed", OLD)));
});

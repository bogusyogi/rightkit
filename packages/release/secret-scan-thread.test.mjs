import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { scanCrateForSecrets } from "./secret-scan.mjs";
import { scanSecretsOnThread } from "./secret-scan-thread.mjs";
import { skipFromSpec } from "./path-skip.mjs";

// 2026-12-02: the repository-wide secret-scan held the gate's event loop for 14 s; it now runs on a worker thread.
test("secret-scan on a thread: same findings as inline, with the skip rule carried as data", async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-secret-thread-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const key = ["AKIA", "IOSFODNN7", "EXAMPLE"].join("");
  fs.mkdirSync(path.join(root, "src"));
  fs.mkdirSync(path.join(root, "ignored"));
  fs.writeFileSync(path.join(root, "src", "a.mjs"), `const k = "${key}";\n`);
  fs.writeFileSync(path.join(root, "ignored", "b.mjs"), `const k = "${key}";\n`);
  fs.writeFileSync(path.join(root, ".env"), "TOKEN=x\n");
  const skipSpec = { kind: "ignored", root, dirs: ["ignored/"], files: [] };
  const inline = scanCrateForSecrets(root, { envTemplates: true, repoRoot: root, skip: skipFromSpec(skipSpec) });
  const threaded = await scanSecretsOnThread(root, { envTemplates: true, repoRoot: root, skipSpec });
  assert.deepEqual([...threaded].sort(), [...inline].sort());
  assert.ok(inline.length > 0, "the planted key is found");
  assert.ok(!inline.some((v) => String(v).includes("ignored/")), "the skip rule keeps ignored paths out");
});

test("path-skip: tracked rule skips untracked files but not parents of tracked ones", () => {
  const base = path.resolve("/repo");
  const skip = skipFromSpec({ kind: "tracked", base, tracked: ["a/b.txt"] });
  assert.equal(skip(path.join(base, "a")), false);
  assert.equal(skip(path.join(base, "a", "b.txt")), false);
  assert.equal(skip(path.join(base, "c.txt")), true);
  assert.equal(skipFromSpec(null), null);
});

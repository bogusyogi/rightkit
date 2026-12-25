import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn } from "node:child_process";
import { fileURLToPath, pathToFileURL } from "node:url";
import { test } from "node:test";
import { isHostSnapshotRoot, serveRequest } from "./gate-serve.mjs";
import { blobOid } from "./snapshot-changes.mjs";
import { treeProvenByChanges, SNAPSHOT_PROOF_COUNTS } from "./snapshot.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
// A Unix socket path holds 104 bytes on macOS and the suite's TMPDIR is already near that, so sockets go under /tmp.
const shortSocketDir = () => (process.platform === "win32" ? null : fs.mkdtempSync("/tmp/rk-"));

test("only the host's own snapshot root may start a server", () => {
  assert.equal(isHostSnapshotRoot(fs.mkdtempSync(path.join(os.tmpdir(), "rk-not-host-")), { platform: "win32" }), false);
  assert.equal(isHostSnapshotRoot("/anything", { platform: "linux" }), true);
});

test("after a proof the server names what changed; a later proof checks those files only; outputs beside the commit leave the tree standing", async () => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-serve-changes-")));
  const dir = path.join(root, "aaaaaaaaaaaaaaaa");
  fs.mkdirSync(path.join(dir, "src"), { recursive: true });
  fs.writeFileSync(path.join(dir, "src", "a.txt"), "a"); fs.writeFileSync(path.join(dir, "b.txt"), "b");
  const entries = [{ path: "src/a.txt", mode: "100644", oid: blobOid(Buffer.from("a")) }, { path: "b.txt", mode: "100644", oid: blobOid(Buffer.from("b")) }];
  const sockets = shortSocketDir();
  const sock = sockets ? path.join(sockets, "test.sock") : `\\\\.\\pipe\\rk-serve-changes-test-${process.pid}-${Date.now()}`;
  const script = `import(${JSON.stringify(pathToFileURL(path.join(here, "gate-serve.mjs")).href)}).then((m) => m.serve({ root: ${JSON.stringify(root)}, listenOn: ${JSON.stringify(sock)} }));`;
  const child = spawn(process.execPath, ["--input-type=module", "-e", script], { stdio: "ignore" });
  const ask = (req) => serveRequest(req, { sock, env: {} });
  try {
    let up = null;
    for (let i = 0; i < 100 && !up; i += 1) { up = ask({ op: "status" }); if (!up) await sleep(100); }
    assert.ok(up?.healthy, "the test server answers and watches");

    const begun = ask({ op: "begin", dir });
    assert.ok(Number.isInteger(begun?.generation));
    assert.equal(ask({ op: "record", dir, tree: "t1", generation: begun.generation })?.ok, true);
    const clean = ask({ op: "check", dir, tree: "t1" });
    assert.equal(clean.clean, true);
    assert.deepEqual(clean.base, { tree: "t1", changed: [], renamed: [] });
    assert.equal(ask({ op: "check", dir, tree: "another" }).base, undefined);

    fs.mkdirSync(path.join(dir, "target", "debug"), { recursive: true });
    fs.writeFileSync(path.join(dir, "target", "debug", "x.o"), "object");
    const afterOutputs = ask({ op: "check", dir, tree: "t1" });
    assert.equal(afterOutputs.clean, false);
    assert.equal(afterOutputs.base.tree, "t1");
    assert.ok(afterOutputs.base.renamed.includes("target"), JSON.stringify(afterOutputs.base));
    assert.ok(![...afterOutputs.base.changed, ...afterOutputs.base.renamed].some((p) => p === "src/a.txt" || p === "b.txt" || p === "src"), "no commit file was touched");
    const before = SNAPSHOT_PROOF_COUNTS.changedFileProofs;
    assert.equal(treeProvenByChanges({ reply: afterOutputs, dir, tree: "t1", entries, objectFormat: "sha1" }), true);
    assert.equal(SNAPSHOT_PROOF_COUNTS.changedFileProofs, before + 1);
    assert.equal(treeProvenByChanges({ reply: afterOutputs, dir, tree: "t2", entries, objectFormat: "sha1" }), false);

    assert.equal(ask({ op: "tree-record", dir, tree: "t1", generation: afterOutputs.generation })?.ok, true);
    const afterTreeRecord = ask({ op: "check", dir, tree: "t1" });
    assert.equal(afterTreeRecord.clean, false);
    assert.deepEqual(afterTreeRecord.base, { tree: "t1", changed: [], renamed: [] });

    fs.writeFileSync(path.join(dir, "src", "a.txt"), "edited");
    const afterEdit = ask({ op: "check", dir, tree: "t1" });
    assert.ok([...afterEdit.base.changed, ...afterEdit.base.renamed].includes("src/a.txt"), JSON.stringify(afterEdit.base));
    assert.equal(treeProvenByChanges({ reply: afterEdit, dir, tree: "t1", entries, objectFormat: "sha1" }), false);
    fs.writeFileSync(path.join(dir, "src", "a.txt"), "a");
    const restored = ask({ op: "check", dir, tree: "t1" });
    assert.equal(treeProvenByChanges({ reply: restored, dir, tree: "t1", entries, objectFormat: "sha1" }), true);

    fs.writeFileSync(path.join(dir, "b.txt"), "b");
    assert.equal(ask({ op: "tree-record", dir, tree: "t1", generation: restored.generation }), null);
  } finally {
    child.kill();
    await sleep(200);
    fs.rmSync(root, { recursive: true, force: true });
    if (sockets) fs.rmSync(sockets, { recursive: true, force: true });
  }
});

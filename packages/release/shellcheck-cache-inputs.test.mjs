import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { buildCacheDigest } from "./bin/rightkit-gate.mjs";

const scan = {
  id: "shellcheck", class: "A", tool: "shellcheck", root: "content",
  args: ["--format=gcc", "--external-sources", "scripts/check.sh"],
};

function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rightkit-shellcheck-key-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const files = new Set();
  const write = (name, content) => {
    const destination = path.join(root, name);
    fs.mkdirSync(path.dirname(destination), { recursive: true });
    fs.writeFileSync(destination, content);
    files.add(name);
  };
  const readBlob = (name) => fs.readFileSync(path.join(root, name), "utf8");
  const objectId = (name) => files.has(name) ? createHash("sha256").update(readBlob(name)).digest("hex") : null;
  const digest = (shellcheckEnv = {}) => {
    let reason;
    const key = buildCacheDigest({
      objectId, listFiles: () => [...files], readBlob, shellcheckRoot: root, shellcheckEnv,
      onKeyError: (_row, error) => assert.fail(error),
      onUncacheable: (row, why) => { assert.equal(row.id, scan.id); reason = why; },
    })(scan);
    return { key, reason };
  };
  write(".shellcheckrc", "disable=SC1091\n");
  return { write, digest };
}

test("ShellCheck key binds entry, tracked configuration and transitive literal sources", (t) => {
  const { write, digest } = fixture(t);
  write("scripts/check.sh", "#!/bin/sh\nset -eu\ncd .\nprintf '%s\\n' 'source outside'\n. scripts/lib.inc\n");
  write("scripts/lib.inc", "source scripts/leaf.inc\n");
  write("scripts/leaf.inc", "VALUE=one\n");
  const initial = digest();
  assert.equal(initial.reason, undefined);
  assert.deepEqual(JSON.parse(initial.key).files.map(([name]) => name), [
    ".shellcheckrc", "scripts/check.sh", "scripts/leaf.inc", "scripts/lib.inc",
  ]);
  write("scripts/leaf.inc", "VALUE=two\n");
  const afterLeaf = digest().key;
  assert.notEqual(afterLeaf, initial.key);
  write(".shellcheckrc", "disable=SC1090\n");
  assert.notEqual(digest().key, afterLeaf);
});

test("ShellCheck keys every tracked shell file and .shellcheckrc; runtime or outside sources do not make the row uncacheable", (t) => {
  const { write, digest } = fixture(t);
  for (const shell of ['. "$SOURCE"', "source ../outside.inc"]) {
    write("scripts/check.sh", `#!/bin/sh\n${shell}\n`);
    const result = digest();
    assert.notEqual(result.key, null);
    assert.equal(result.reason, undefined);
    assert.deepEqual(JSON.parse(result.key).files.map(([name]) => name), [".shellcheckrc", "scripts/check.sh"]);
  }
  write("scripts/check.sh", "#!/bin/sh\nif true; then cd .; fi\nfor f in a b; do echo \"$f\"; done\n");
  assert.equal(digest().reason, undefined);
  write("scripts/check.sh", "#!/bin/bash\n# shellcheck shell=bash disable=SC2164,SC2086  # kept exactly as run\ncd .\n");
  assert.equal(digest().reason, undefined);
  write("scripts/check.sh", "#!/bin/sh\nif true; then . scripts/lib.inc; fi\n");
  write("scripts/lib.inc", "VALUE=one\n");
  assert.deepEqual(JSON.parse(digest().key).files.map(([name]) => name), [".shellcheckrc", "scripts/check.sh", "scripts/lib.inc"]);
  write("scripts/check.sh", "#!/bin/sh\ncd .\n");
  write("scripts/.shellcheckrc", "source-path=../outside\n");
  assert.match(digest().reason, /scripts\/\.shellcheckrc:1: unsupported ShellCheck configuration/);
  assert.match(digest({ SHELLCHECK_OPTS: "--source-path=../outside" }).reason, /SHELLCHECK_OPTS/);
});

test("ShellCheck source-path annotation is cacheable when its tracked source is keyed", (t) => {
  const { write, digest } = fixture(t);
  write("scripts/lib.sh", "#!/bin/sh\n");
  write("scripts/check.sh", '#!/bin/sh\n# shellcheck source-path=SCRIPTDIR source=lib.sh\n. "$HERE/lib.sh"\n');
  const result = digest();
  assert.notEqual(result.key, null);
  assert.deepEqual(JSON.parse(result.key).files.map(([name]) => name), [".shellcheckrc", "scripts/check.sh", "scripts/lib.sh"]);
});

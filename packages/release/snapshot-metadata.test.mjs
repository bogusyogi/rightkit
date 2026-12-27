// rightkit#1311: on a broker host the gate's Cargo reads inside the managed snapshot (unit discovery, workspace members) are carried read-only
// requests with a verified signed receipt, never root requests (RustRight refuses those: "a root request cannot run inside a managed snapshot").
// Tests titled "real broker" run against an isolated REAL RustRight broker (test-support/real-broker.mjs), which itself refuses a root request inside the
// snapshots directory; "data:" tests call production functions with constructed inputs and are not broker evidence.
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { carriedReadOnlyScan, carriedScanRefusal } from "./snapshot-metadata.mjs";
const emptyConfig = path.join(fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-sm-cfg-"))), "gitconfig");
fs.writeFileSync(emptyConfig, "[maintenance]\n\tauto = false\n");
Object.assign(process.env, { GIT_CONFIG_GLOBAL: emptyConfig, GIT_CONFIG_NOSYSTEM: "1", GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" });
test("the shapes the broker admits as a carried read-only request: metadata, fetch --locked, deny, audit --db --no-fetch; nothing else", () => {
  const ok = [
    ["metadata", "--no-deps", "--format-version", "1", "--locked"], ["metadata", "--format-version", "1", "--no-deps"], ["metadata", "--frozen"], ["metadata", "--locked", "--offline"],
    ["metadata", "--format-version", "1", "--locked"], // full metadata, online (cargo-deny's aux metadata)
    ["fetch", "--locked"],
    ["deny", "--frozen", "--metadata-path", "/abs/m.json", "--config", "/abs/deny.toml", "check"], ["deny", "check"], ["deny", "--config", "/abs/deny.toml", "check"],
    ["audit", "--db", "/abs/db", "--no-fetch"], ["audit", "--no-fetch", "--db", "/abs/db"],
    ["fmt", "--all", "--check"], ["fmt", "-p", "a", "--check"], // rustright command_policy.rs fmt_check_shape
    ["package", "-p", "a", "--list", "--locked"], ["package", "-p", "a", "--list", "--locked", "--allow-dirty"], ["package", "-p", "a", "--list", "--allow-dirty", "--locked"], // rustright command_policy.rs:407-409
  ];
  for (const argv of ok) assert.equal(carriedReadOnlyScan(argv), true, `${argv.join(" ")}: ${carriedScanRefusal(argv)}`);
  const no = [
    ["metadata", "--offline"], ["metadata"], ["metadata", "--format-version", "2", "--locked"], ["metadata", "--locked", "--locked"],
    ["metadata", "--no-deps", "--config", "x=y"], ["metadata", "--no-deps", "-Zfoo"], ["metadata", "--", "--no-deps"], ["metadata", "--no-deps", "--manifest-path", "/x/Cargo.toml"], ["+nightly", "metadata", "--no-deps"],
    ["fetch"], ["fetch", "--locked", "--offline"], ["fetch", "--locked", "--config", "x=y"], ["fetch", "--frozen"],
    ["deny", "check", "--hide-inclusion-graph"], ["deny", "--frozen", "--frozen", "check"], ["deny", "--config=/abs/deny.toml", "check"], ["deny", "--metadata-path", "m.json", "check"], ["deny", "--frozen"],
    ["deny", "--offline", "check"], ["deny", "--config", "/abs/deny.toml", "--", "check"], ["deny", "--workspace", "check"], ["deny", "-Z", "x", "check"],
    ["fmt"], ["fmt", "--check"], ["fmt", "--all"], ["fmt", "-p", "a"], ["fmt", "-p", "--check"], ["fmt", "--all", "--check", "--", "--edition", "2021"], ["fmt", "--check", "--all"], ["fmt", "-p", "a", "--check", "--all"],
    ["audit"], ["audit", "--db", "/abs/db"], ["audit", "--no-fetch"], ["audit", "--db", "rel", "--no-fetch"], ["audit", "--db", "/abs/db", "--no-fetch", "--deny", "warnings"], ["audit", "--db=/abs/db", "--no-fetch"],
    ["package", "--list", "--locked"], ["package", "-p", "a", "--list"], ["package", "-p", "a", "--locked"], ["package", "-p", "a", "--list", "--locked", "--list"], ["package", "-p", "a", "--list", "--locked", "--no-verify"], ["package", "-p", "--list", "--locked"], ["package", "--workspace", "--list", "--locked"], ["package", "-p", "a", "--list", "--locked", "--config", "x=y"],
    ["build", "--locked"], ["check"], ["--version"], ["tree", "--locked"], ["about", "generate", "--frozen"],
  ];
  for (const argv of no) assert.equal(carriedReadOnlyScan(argv), false, argv.join(" "));
});
test("the files a carried deny reads and the database a carried audit reads must exist, be of the right kind and lie outside the live checkout", (t) => {
  const base = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-sm-shape-")));
  t.after(() => fs.rmSync(base, { recursive: true, force: true }));
  const checkout = path.join(base, "checkout"); const gateOwned = path.join(base, "gate");
  fs.mkdirSync(path.join(checkout, "db"), { recursive: true }); fs.mkdirSync(path.join(gateOwned, "db"), { recursive: true });
  fs.writeFileSync(path.join(checkout, "deny.toml"), ""); fs.writeFileSync(path.join(gateOwned, "deny.toml"), ""); fs.writeFileSync(path.join(gateOwned, "m.json"), "{}");
  fs.symlinkSync(path.join(checkout, "deny.toml"), path.join(gateOwned, "link.toml"));
  const refusal = (argv) => carriedScanRefusal(argv, { checkout });
  assert.equal(refusal(["deny", "--frozen", "--metadata-path", path.join(gateOwned, "m.json"), "--config", path.join(gateOwned, "deny.toml"), "check"]), null);
  assert.equal(refusal(["audit", "--db", path.join(gateOwned, "db"), "--no-fetch"]), null);
  assert.match(refusal(["deny", "--config", path.join(checkout, "deny.toml"), "check"]), /inside the live checkout/, "the checkout's own deny.toml is never named");
  assert.match(refusal(["deny", "--config", path.join(gateOwned, "link.toml"), "check"]), /inside the live checkout/, "a link into the checkout is the checkout");
  assert.match(refusal(["audit", "--db", path.join(checkout, "db"), "--no-fetch"]), /inside the live checkout/);
  assert.match(refusal(["deny", "--config", path.join(gateOwned, "absent.toml"), "check"]), /does not exist/);
  assert.match(refusal(["deny", "--config", path.join(gateOwned, "db"), "check"]), /not a file/);
  assert.match(refusal(["audit", "--db", path.join(gateOwned, "m.json"), "--no-fetch"]), /not a directory/);
});

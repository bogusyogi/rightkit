import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import { buildCacheDigest } from "./bin/rightkit-gate.mjs";
import { parseLock } from "./lock-graph.mjs";

// A repo shaped like Pulse: crate pulse-core has a lib and a bin; the bin (src/main.rs) include_str!s the root package.json.
// pulse-gateway depends on pulse-core's lib only. A change to package.json must reach only what compiles the bin.
const LOCK = `
[[package]]
name = "pulse-core"
version = "0.1.0"

[[package]]
name = "pulse-gateway"
version = "0.1.0"
dependencies = ["pulse-core"]
`;
const units = [{ name: "pulse-core", dir: "core" }, { name: "pulse-gateway", dir: "gateway" }];

function keys(packageJson) {
  const files = {
    "package.json": packageJson,
    "Cargo.toml": '[workspace]\nmembers = ["core", "gateway"]\n',
    "core/Cargo.toml": '[package]\nname = "pulse-core"\n',
    "core/src/lib.rs": "pub fn lib() {}\n",
    "core/src/main.rs": 'fn main() { let _ = include_str!("../../package.json"); }\n',
    "gateway/Cargo.toml": '[package]\nname = "pulse-gateway"\n',
    "gateway/src/main.rs": "fn main() { pulse_core::lib(); }\n",
  };
  const dirs = new Set(["."]);
  for (const f of Object.keys(files)) { const p = f.split("/"); for (let i = 1; i < p.length; i += 1) dirs.add(p.slice(0, i).join("/")); }
  const blob = (f) => { if (!(f in files)) throw new Error("absent " + f); return files[f]; };
  const objectId = (p) => (p in files ? createHash("sha1").update(files[p]).digest("hex") : dirs.has(p) ? createHash("sha1").update(Object.keys(files).filter((f) => f.startsWith(p + "/")).map((f) => f + files[f]).join("\0")).digest("hex") : null);
  const digest = buildCacheDigest({
    objectId, headTree: "tree", rustUnits: units, cargoDir: ".", rustLock: parseLock(LOCK), crateFeatures: {},
    listFiles: (d) => Object.keys(files).filter((f) => d === "." || f.startsWith(d + "/")), readBlob: blob,
    onKeyError: (_scan, error) => assert.fail(error),
  });
  const row = (id, args) => digest({ id, class: "B", args });
  return {
    docCoreLib: row("doc:pulse-core", ["cargo", "doc", "--no-deps", "--lib", "-p", "pulse-core", "--locked"]),
    clippyCore: row("clippy:pulse-core:0", ["cargo", "clippy", "-p", "pulse-core", "--no-deps", "--all-targets", "--locked"]),
    clippyGateway: row("clippy:pulse-gateway", ["cargo", "clippy", "-p", "pulse-gateway", "--no-deps", "--all-targets", "--locked"]),
  };
}

test("a file only the bin include_str!s does not key a --lib doc row or a crate that depends on the lib; it still keys the bin's own clippy row", () => {
  const before = keys('{"scripts":{"test":"a"}}');
  const after = keys('{"scripts":{"repo-checks":"a"}}');
  assert.notEqual(before.clippyCore, after.clippyCore, "clippy --all-targets compiles the bin: it must miss");
  assert.equal(before.docCoreLib, after.docCoreLib, "doc --lib never reads src/main.rs: it must hit (cargo rebuilds 0 units)");
  assert.equal(before.clippyGateway, after.clippyGateway, "a dependent compiles only the lib of pulse-core: it must hit");
});

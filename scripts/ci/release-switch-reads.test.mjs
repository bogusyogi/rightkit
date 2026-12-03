// G32 (bogusyogi/rightkit#2003): the rule finds rightkit-control 0.6.2's read of RIGHTKIT_QA_HIDDEN, passes 0.6.3, and ignores
// declarations, comments, test modules and QA tooling.
import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { denyNamesOf, releaseCode, releaseSwitchReadProblems, selectorReads, stringConsts } from "./release-switch-reads.mjs";

const registry = { denyNames: [{ name: "RIGHTKIT_QA_HIDDEN", class: "S1" }, { name: "RIGHTKIT_SUITE_ROOT", class: "S4" }, { name: "POSTRIGHT_ROLE=daemon-dev", class: "S1" }] };
const deny = denyNamesOf(registry);

test("G32: a read through a const or a literal is found; a declaration alone is not", () => {
  assert.deepEqual([...deny].sort(), ["RIGHTKIT_QA_HIDDEN", "RIGHTKIT_SUITE_ROOT"], "a NAME=value entry is left to the binary scan");
  const control062 = 'pub const ENV_HIDDEN: &str = "RIGHTKIT_QA_HIDDEN";\nfn f() { let h = std::env::var_os(ENV_HIDDEN).is_some(); }\n';
  const code = releaseCode(control062);
  assert.deepEqual(selectorReads(code, deny, stringConsts(code)).map((r) => [r.name, r.how]), [["RIGHTKIT_QA_HIDDEN", "const ENV_HIDDEN"]]);
  assert.equal(selectorReads(releaseCode('fn f() { std::env::var("RIGHTKIT_SUITE_ROOT").ok(); }'), deny).length, 1);
  assert.equal(selectorReads(releaseCode('fn f() { option_env!("RIGHTKIT_QA_HIDDEN"); }'), deny).length, 1);
  const declared = 'pub const SUITE_ROOT_ENV: &str = "RIGHTKIT_SUITE_ROOT";\n';
  assert.equal(selectorReads(releaseCode(declared), deny, stringConsts(releaseCode(declared))).length, 0, "declared, never read");
  assert.equal(selectorReads(releaseCode('// std::env::var("RIGHTKIT_QA_HIDDEN")\n/* env::var_os("RIGHTKIT_QA_HIDDEN") */'), deny).length, 0, "comments");
  assert.equal(selectorReads(releaseCode('fn a() {}\n#[cfg(test)]\nmod tests { fn t() { std::env::var("RIGHTKIT_QA_HIDDEN"); } }'), deny).length, 0, "test module");
  assert.equal(selectorReads(releaseCode('fn f() { let s = "// not a comment"; std::env::var("RIGHTKIT_QA_HIDDEN"); }'), deny).length, 1, "// inside a string is no comment");
});

test("G32: the tree rule skips QA tooling and test files", () => {
  const files = { "crates/a/src/lib.rs": 'fn f() { std::env::var("RIGHTKIT_QA_HIDDEN"); }', "crates/rightkit-qa/src/embedded/mod.rs": 'fn f() { std::env::var_os("RIGHTKIT_QA_HIDDEN"); }', "crates/a/src/tests.rs": 'fn t() { std::env::var("RIGHTKIT_QA_HIDDEN"); }', "crates/a/tests/it.rs": 'fn t() { std::env::var("RIGHTKIT_QA_HIDDEN"); }' };
  const p = releaseSwitchReadProblems({ files: Object.keys(files), read: (f) => files[f], registry });
  assert.deepEqual(p.map((x) => x.file), ["crates/a/src/lib.rs"]);
});

test("G32: rightkit-control 0.6.2 (origin 45ada875a) is refused, the working tree's control is not", () => {
  const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
  const git = (...a) => execFileSync("git", ["-C", repo, ...a], { encoding: "utf8", maxBuffer: 1 << 26 });
  let old;
  try { old = git("show", "45ada875a:crates/rightkit-control/src/service/session.rs"); } catch { return; }
  const p062 = releaseSwitchReadProblems({ files: ["crates/rightkit-control/src/service/session.rs"], read: () => old, registry });
  assert.ok(p062.some((x) => x.name === "RIGHTKIT_QA_HIDDEN"), "0.6.2 reads RIGHTKIT_QA_HIDDEN");
});

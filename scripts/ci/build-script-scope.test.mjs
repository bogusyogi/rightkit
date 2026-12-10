import assert from "node:assert/strict";
import crypto from "node:crypto";
import test from "node:test";
import { buildScriptFindings, buildScriptScopeProblems } from "./build-script-scope.mjs";

const sha256 = (t) => crypto.createHash("sha256").update(t).digest("hex");
const run = (tree, exceptions = {}) => buildScriptScopeProblems({ files: Object.keys(tree), read: (f) => tree[f], sha256, exceptions });

// The shape of rightkit-context-runtime 0.1.7 (#2184): git runs on a root guessed from the crate's parents.
const GIT_WATCH = `fn root(m: &Path) -> Option<PathBuf> { m.parent()?.parent().map(PathBuf::from) }
fn git(dir: &Path, args: &[&str]) -> Option<String> { let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().ok()?; None }
fn main() { if let Some(head) = git(&root, &["rev-parse", "--git-path", "HEAD"]) { println!("cargo:rerun-if-changed={}", head); } }`;

test("a build script that runs git and climbs out of its crate is refused", () => {
  const kinds = buildScriptFindings(GIT_WATCH).map((f) => f.kind);
  assert.deepEqual(kinds, ["git", "climbs"]);
  assert.equal(run({ "crates/x/build.rs": GIT_WATCH }).length, 1);
});

test("a literal watch outside the crate is refused; the crate's own files and environment are not", () => {
  assert.deepEqual(buildScriptFindings(`fn main() { println!("cargo:rerun-if-changed=../shared/x.h"); }`).map((f) => f.kind), ["watches-outside"]);
  assert.deepEqual(buildScriptFindings(`fn main() { println!("cargo:rerun-if-changed=/etc/x"); }`).map((f) => f.kind), ["watches-outside"]);
  const own = `fn main() { println!("cargo:rerun-if-changed=build.rs"); println!("cargo:rerun-if-changed=src/bridge.m"); println!("cargo:rerun-if-env-changed=GGML_SRC"); }`;
  assert.deepEqual(run({ "crates/x/build.rs": own }), []);
});

test("a comment naming git is not a finding; vendored build scripts are not judged", () => {
  assert.deepEqual(buildScriptFindings(`// we never run "git" or read .git/HEAD here\nfn main() {}`), []);
  assert.deepEqual(run({ "vendor/tauri-runtime-wry/build.rs": GIT_WATCH }), []);
});

test("a record holds only at the reviewed sha256 and kinds, needs a reason, and the list only shrinks", () => {
  const file = "crates/x/build.rs";
  const record = (over = {}) => ({ exceptions: [{ file, sha256: sha256(GIT_WATCH), kinds: ["git", "climbs"], reason: "named root only", ...over }] });
  assert.deepEqual(run({ [file]: GIT_WATCH }, record()), []);
  assert.match(run({ [file]: GIT_WATCH }, record({ sha256: "0".repeat(64) }))[0].problem, /changed since/);
  assert.equal(run({ [file]: GIT_WATCH }, record({ kinds: ["git"] })).length, 1);
  assert.equal(run({ [file]: GIT_WATCH }, record({ reason: " " })).length, 1);
  assert.match(run({ [file]: "fn main() {}" }, record())[0].problem, /no finding any more/);
});

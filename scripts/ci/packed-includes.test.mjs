import assert from "node:assert/strict";
import test from "node:test";
import { cargoPattern, packedIncludeProblems } from "./packed-includes.mjs";

const problems = (include, tree, extra = {}) => {
  const files = Object.fromEntries(Object.entries(tree).map(([file, text]) => [`crates/rightkit-a/${file}`, text]));
  return packedIncludeProblems({ crates: [{ name: "rightkit-a", dir: "crates/rightkit-a", include, ...extra }], files: Object.keys(files), read: (file) => files[file] }).map((p) => p.problem);
};
const badge = { "src/lib.rs": "//! a\nconst D: &[u8] = include_bytes!(\"../assets/badge.png\");\n", "assets/badge.png": "" };

test("an included file the package leaves out is named with its line (rightkit-tauri-shell 0.10.7)", () => {
  assert.deepEqual(problems(["src/**"], badge), ["crates/rightkit-a/src/lib.rs:2 includes assets/badge.png, which the package rightkit-a leaves out: an app does not compile with it"]);
  assert.deepEqual(problems(["src/**", "assets/**"], badge), []);
  assert.equal(problems(undefined, badge, { exclude: ["/assets"] }).length, 1);
  assert.deepEqual(problems(undefined, badge, { exclude: ["fixtures/"] }), []);
});

test("a path from the manifest folder is read too; tests and files that are not packed are left alone", () => {
  const text = 'const A: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/a.tsv"));\n';
  assert.equal(problems(["src/**"], { "src/a.rs": text, "data/a.tsv": "" }).length, 1);
  assert.deepEqual(problems(["src/**"], { "tests/a.rs": text, "dev/a.rs": text, "data/a.tsv": "" }), []);
  assert.deepEqual(problems(["src/**"], { "src/a.rs": `#[cfg(test)]\nmod tests {\n    ${text}}\n`, "data/a.tsv": "" }), [], "an app compiles no tests");
  assert.deepEqual(problems(["src/**"], { "src/a.rs": 'include!("missing.rs");\n' }), [], "a file that is not there at all fails the build itself");
});

test("Cargo's patterns: a bare name anywhere, a path from the crate, one star stops at a slash", () => {
  assert.ok(cargoPattern("*.md")("docs/a.md") && cargoPattern("src/**")("src/a/b.rs") && cargoPattern("/README.md")("README.md") && cargoPattern("assets")("assets/a/b.png"));
  assert.ok(!cargoPattern("src/*.rs")("src/a/b.rs") && !cargoPattern("src/**")("other/src/a.rs"));
});

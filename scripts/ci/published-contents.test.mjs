import assert from "node:assert/strict";
import test from "node:test";
import { testAttribute, frozenContentProblems, globMatcher, isPackaged, moduleParents, packageGlobs, publishedVersions, withoutTestCode } from "./published-contents.mjs";

const manifest = (version, extra = "") => `[package]\nname = "rightkit-http"\nversion = "${version}"\n${extra}\n[dependencies]\nserde = "1"\n`;
const INCLUDE = 'include = ["src/**", "README.md", "CHANGELOG.md"]\n';
const feed = (current, legacy = []) => ({ registry: { cargo: { "rightkit-http": current } }, legacyCargo: { "rightkit-http": legacy } });
const PUBLISHED = publishedVersions(feed("0.4.0", ["0.3.9"]));

test("include and exclude are read from [package] only, on one line or several", () => {
  assert.deepEqual(packageGlobs(manifest("0.1.0", INCLUDE)), { include: ["src/**", "README.md", "CHANGELOG.md"], exclude: null });
  assert.deepEqual(packageGlobs(`[package]\nname = "x"\nexclude = [\n  "tests/fixtures/**", # big\n  "/bench",\n]\n`), { include: null, exclude: ["tests/fixtures/**", "/bench"] });
  assert.deepEqual(packageGlobs(`[package]\nname = "x"\n[badges]\ninclude = ["src/**"]\n`), { include: null, exclude: null });
});

test("globs match the way Cargo's gitignore-style patterns do", () => {
  assert.equal(globMatcher("src/**")("src/a/b.rs"), true);
  assert.equal(globMatcher("src/**")("tests/a.rs"), false);
  assert.equal(globMatcher("README.md")("README.md"), true);
  assert.equal(globMatcher("*.md")("docs/x.md"), true);
  assert.equal(globMatcher("/bench")("bench/x.rs"), true);
  assert.equal(globMatcher("/bench")("src/bench/x.rs"), false);
  assert.equal(globMatcher("data")("data/models/a.bin"), true);
});

test("Cargo.toml is always packaged; include limits the rest; otherwise exclude and target/ are left out", () => {
  const inc = packageGlobs(manifest("0.1.0", INCLUDE));
  assert.equal(isPackaged("Cargo.toml", inc), true);
  assert.equal(isPackaged("src/lib.rs", inc), true);
  assert.equal(isPackaged("tests/it.rs", inc), false);
  const exc = { include: null, exclude: ["tests/fixtures/**"] };
  assert.equal(isPackaged("tests/it.rs", exc), true);
  assert.equal(isPackaged("tests/fixtures/big.bin", exc), false);
  assert.equal(isPackaged("target/release/x", exc), false);
});

test("a negated pattern re-includes or drops, the last match winning, as cargo package --list does", () => {
  const exc = { include: null, exclude: ["tests/*", "!tests/fixture.rs"] };
  assert.equal(isPackaged("tests/fixture.rs", exc), true);
  assert.equal(isPackaged("tests/other.rs", exc), false);
  const inc = { include: ["src/**", "!src/bin/dev.rs"], exclude: null };
  assert.equal(isPackaged("src/lib.rs", inc), true);
  assert.equal(isPackaged("src/bin/dev.rs", inc), false);
});

test("published versions are the registry's and the legacy list's, from every feed given", () => {
  const both = publishedVersions(feed("0.4.0"), { registry: { cargo: {} } });
  assert.equal(both.get("rightkit-http").has("0.4.0"), true);
  assert.deepEqual([...PUBLISHED.get("rightkit-http")].sort(), ["0.3.9", "0.4.0"]);
});

const pair = (beforeVersion, afterVersion, files, { extra = INCLUDE, beforeDir = "crates/rightkit-http", afterDir = beforeDir } = {}) => ({
  beforeDir, afterDir, before: manifest(beforeVersion, extra), after: manifest(afterVersion, extra), files,
});
const run = (p, published = PUBLISHED) => frozenContentProblems({ pairs: [p], published });

test("a packaged change at a published version is refused, naming the files", () => {
  assert.deepEqual(run(pair("0.4.0", "0.4.0", ["src/lib.rs", "tests/it.rs"])), [{ kind: "contents", dir: "crates/rightkit-http", crate: "rightkit-http", version: "0.4.0", was: "0.4.0", files: ["src/lib.rs"] }]);
});

test("a push that also deletes the version from the feed is still refused: either revision's feed counts", () => {
  const union = publishedVersions(feed("0.4.0"), { registry: { cargo: {} }, legacyCargo: {} });
  assert.equal(run(pair("0.4.0", "0.4.0", ["src/lib.rs"]), union).length, 1);
});

test("moving the version back onto a published one, or lowering it, is refused even with no file listed", () => {
  assert.deepEqual(run(pair("0.4.1", "0.4.0", [])).map((p) => p.kind), ["lowered"]);
  assert.deepEqual(run(pair("0.3.8", "0.3.9", [])).map((p) => p.kind), ["onto-published"]);
});

test("a moved folder is the same crate: its changed files are checked at the new folder", () => {
  assert.deepEqual(run(pair("0.4.0", "0.4.0", ["src/lib.rs"], { afterDir: "crates/rightkit-http2" })).map((p) => [p.kind, p.dir]), [["contents", "crates/rightkit-http2"]]);
});

test("a raised version, an unpublished version, a change outside the package or an inherited raise passes", () => {
  assert.deepEqual(run(pair("0.4.0", "0.4.1", ["src/lib.rs"])), []);
  assert.deepEqual(run(pair("0.4.1", "0.4.1", ["src/lib.rs"])), []);
  assert.deepEqual(run(pair("0.4.0", "0.4.0", ["tests/it.rs", "examples/demo.rs"])), []);
  const inherited = `[package]\nname = "rightkit-http"\nversion.workspace = true\n`;
  const root = (v) => `[workspace.package]\nversion = "${v}"\n`;
  assert.deepEqual(frozenContentProblems({ pairs: [{ beforeDir: "crates/rightkit-http", afterDir: "crates/rightkit-http", before: inherited, after: inherited, files: ["src/lib.rs"] }], beforeRoot: root("0.4.0"), afterRoot: root("0.4.1"), published: PUBLISHED }), []);
});

test("a file the old include list shipped and the new one drops still counts", () => {
  const p = { beforeDir: "crates/rightkit-http", afterDir: "crates/rightkit-http", before: manifest("0.4.0", 'include = ["src/**", "data/**"]\n'), after: manifest("0.4.0", 'include = ["src/**"]\n'), files: ["data/table.json"] };
  assert.deepEqual(run(p).map((x) => x.files), [["data/table.json"]]);
});

// Owner ruling, 2026-12-23: a change that is only test code needs no version.
const LIB = "pub fn double(n: u32) -> u32 {\n    n * 2\n}\n";
const BLOCK = "\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn doubles() {\n        assert_eq!(double(2), 4);\n    }\n}\n";
const texts = (before, after) => (side, rel) => (side === "before" ? before : after)[rel];
const judged = (before, after, version = "0.4.0") => run({ ...pair(version, version, [...new Set([...Object.keys(before), ...Object.keys(after)])], { extra: "" }), read: texts(before, after) }).flatMap((p) => p.files);
test("a test block added to a published crate passes; one product line changed beside it is refused", () => {
  assert.deepEqual(judged({ "src/lib.rs": LIB }, { "src/lib.rs": LIB + BLOCK }), []);
  assert.deepEqual(judged({ "src/lib.rs": LIB + BLOCK }, { "src/lib.rs": LIB }), []);
  assert.deepEqual(judged({ "src/lib.rs": LIB + BLOCK }, { "src/lib.rs": LIB + BLOCK.replace("double(2), 4", "double(3), 6") }), []);
  assert.deepEqual(judged({ "src/lib.rs": LIB }, { "src/lib.rs": LIB.replace("n * 2", "n + n") + BLOCK }), ["src/lib.rs"]);
});
test("a raw string with a closing brace in column 0 inside the block is refused, not passed", () => {
  const sly = "\n#[cfg(test)]\nmod tests {\n    const S: &str = r#\"\n}\n\"#;\n}\npub fn extra() {}\n";
  assert.deepEqual(judged({ "src/lib.rs": LIB }, { "src/lib.rs": LIB + sly }), ["src/lib.rs"]);
  assert.deepEqual(judged({ "src/lib.rs": LIB }, { "src/lib.rs": LIB + "\n#[cfg(test)]\nmod tests {\n    const S: &str = r#\"\n}\n\"#;\n}\n" }), ["src/lib.rs"]);
});
test("no other test form is excepted: a cfg(test) fn, use or const, an attribute and mod line at two depths, or a block that never closes", () => {
  for (const added of ["\n#[cfg(test)]\nfn helper() {}\n", "\n#[cfg(test)]\nuse std::fmt;\n", "\n#[cfg(test)]\nconst N: u32 = 1;\n", "\n    #[cfg(test)]\nmod tests {\n}\n", "\n#[cfg(test)]\nmod tests {\n    fn open() {}\n", "\n#[cfg(not(test))]\nmod tests {\n}\n"])
    assert.deepEqual(judged({ "src/lib.rs": LIB }, { "src/lib.rs": LIB + added }), ["src/lib.rs"], added);
});
test("a test module declared on two lines and its own file pass; the same file under a plain mod line is refused", () => {
  const decl = LIB + "\n#[cfg(test)]\nmod tests;\n";
  assert.deepEqual(judged({ "src/lib.rs": LIB }, { "src/lib.rs": decl, "src/tests.rs": "use super::*;\n" }), []);
  assert.deepEqual(judged({ "src/lib.rs": decl, "src/tests.rs": "use super::*;\n" }, { "src/lib.rs": decl, "src/tests.rs": "use super::*;\n// more\n" }), []);
  assert.deepEqual(judged({ "src/net.rs": "pub fn a() {}\n" }, { "src/net.rs": "pub fn a() {}\n\n#[cfg(test)]\nmod checks;\n", "src/net/checks.rs": "" + "// t\n" }), []);
  assert.deepEqual(judged({ "src/lib.rs": LIB }, { "src/lib.rs": LIB + "\nmod tests;\n", "src/tests.rs": "use super::*;\n" }), ["src/lib.rs", "src/tests.rs"]);
  // Product at the old revision, a test module at the new one: the product code it held is gone, so it counts.
  assert.deepEqual(judged({ "src/lib.rs": LIB + "\nmod tests;\n", "src/tests.rs": "pub fn real() {}\n" }, { "src/lib.rs": decl, "src/tests.rs": "pub fn real() {}\n" }), ["src/lib.rs", "src/tests.rs"]);
  // A file below the test module's own file is not excepted.
  assert.deepEqual(judged({ "src/lib.rs": decl, "src/tests.rs": "mod deep;\n" }, { "src/lib.rs": decl, "src/tests.rs": "mod deep;\n", "src/tests/deep.rs": "// x\n" }), ["src/tests/deep.rs"]);
});
test("Cargo.toml: a [dev-dependencies] change passes; a dependency change or any other dev form is refused", () => {
  const toml = (tail) => manifest("0.4.0") + tail;
  assert.deepEqual(judged({ "Cargo.toml": toml("") }, { "Cargo.toml": toml("\n[dev-dependencies]\ntempfile = \"3\"\n") }), []);
  assert.deepEqual(judged({ "Cargo.toml": toml("\n[dev-dependencies]\ntempfile = \"3\"\n\n[features]\nx = []\n") }, { "Cargo.toml": toml("\n[dev-dependencies]\ntempfile = \"3.1\"\n\n[features]\nx = []\n") }), []);
  assert.deepEqual(judged({ "Cargo.toml": toml("") }, { "Cargo.toml": toml("\n[dev-dependencies]\ntempfile = \"3\"\n\n[features]\nx = []\n") }), ["Cargo.toml"]);
  assert.deepEqual(judged({ "Cargo.toml": toml("") }, { "Cargo.toml": toml("").replace('serde = "1"', 'serde = "1.0.200"') }), ["Cargo.toml"]);
  assert.deepEqual(judged({ "Cargo.toml": toml("") }, { "Cargo.toml": toml("\n[target.'cfg(unix)'.dev-dependencies]\nlibc = \"0.2\"\n") }), ["Cargo.toml"]);
  assert.deepEqual(judged({ "Cargo.toml": toml("") }, { "Cargo.toml": toml("\n[dev-dependencies.tempfile]\nversion = \"3\"\n") }), ["Cargo.toml"]);
});
test("files that are neither Rust nor Cargo.toml, and callers that give no texts, are judged by their bytes as before", () => {
  assert.deepEqual(judged({ "README.md": "a\n" }, { "README.md": "b\n" }), ["README.md"]);
  assert.equal(withoutTestCode("README.md", "#[cfg(test)]\nmod t {\n}\n"), "#[cfg(test)]\nmod t {\n}\n");
  assert.deepEqual(moduleParents("src/net/checks.rs"), { name: "checks", parents: ["src/net/mod.rs", "src/net.rs"] });
  assert.deepEqual(moduleParents("src/tests/mod.rs"), { name: "tests", parents: ["src/mod.rs", "src.rs", "src/lib.rs", "src/main.rs"] });
  assert.equal(moduleParents("build.rs"), null);
});
test("a test block inside a platform module passes at its own depth; a raw string with a brace at that depth is refused", () => {
  const host = (inner) => `#[cfg(unix)]\nmod unix {\n    pub fn id() -> u32 {\n        1\n    }\n${inner}}\n`;
  const block = "\n    #[cfg(test)]\n    mod tests {\n        #[test]\n        fn one() {\n            assert_eq!(super::id(), 1);\n        }\n    }\n";
  assert.deepEqual(judged({ "src/host_identity.rs": host("") }, { "src/host_identity.rs": host(block) }), []);
  assert.deepEqual(judged({ "src/host_identity.rs": host("") }, { "src/host_identity.rs": host("\n    #[cfg(test)]\n    mod tests;\n") }), []);
  assert.deepEqual(judged({ "src/host_identity.rs": host("") }, { "src/host_identity.rs": host(block).replace("        1\n", "        2\n") }), ["src/host_identity.rs"]);
  const sly = "\n    #[cfg(test)]\n    mod tests {\n        const S: &str = r#\"\n    }\n\"#;\n    }\n";
  assert.deepEqual(judged({ "src/host_identity.rs": host("") }, { "src/host_identity.rs": host(sly) }), ["src/host_identity.rs"]);
});
test("a Rust file under the crate's tests/ needs no version unless src or build.rs names it; other files there count as before", () => {
  const src = (lib, build = "fn main() {}\n") => () => [lib, build];
  const tried = (files, lib, build) => run({ ...pair("0.4.0", "0.4.0", files, { extra: "" }), read: texts(Object.fromEntries(files.map((f) => [f, "a\n"])), Object.fromEntries(files.map((f) => [f, "b\n"]))), sources: src(lib, build) }).flatMap((p) => p.files);
  assert.deepEqual(tried(["tests/journey.rs", "tests/common/mod.rs"], LIB), []);
  assert.deepEqual(tried(["tests/journey.rs", "tests/fixtures/input.json", "src/lib.rs"], LIB), ["src/lib.rs", "tests/fixtures/input.json"]);
  assert.deepEqual(tried(["tests/shared.rs"], LIB + '#[cfg(test)]\n#[path = "../tests/shared.rs"]\nmod shared;\n'), ["tests/shared.rs"]);
  assert.deepEqual(tried(["tests/table.rs"], LIB + 'const T: &str = include_str!(\n    "../tests/table.rs"\n);\n'), ["tests/table.rs"]);
  assert.deepEqual(tried(["tests/gen.rs"], LIB, 'fn main() {\n    include!("tests/gen.rs");\n}\n'), ["tests/gen.rs"]);
  // No source texts given (an older caller): judged like any other file.
  assert.deepEqual(run({ ...pair("0.4.0", "0.4.0", ["tests/journey.rs"], { extra: "" }), read: texts({ "tests/journey.rs": "a\n" }, { "tests/journey.rs": "b\n" }) }).flatMap((p) => p.files), ["tests/journey.rs"]);
});

test("cfg(all(test, ...)) is test code like cfg(test): a block and a module file under it pass", () => {
  const block = BLOCK.replace("#[cfg(test)]", '#[cfg(all(test, target_os = "macos"))]');
  assert.notEqual(block, BLOCK);
  assert.deepEqual(judged({ "src/lib.rs": LIB }, { "src/lib.rs": LIB + block }), []);
  const decl = LIB + "\n#[cfg(all(unix, test, feature = \"a,b\"))]\nmod tests;\n";
  assert.deepEqual(judged({ "src/lib.rs": LIB }, { "src/lib.rs": decl, "src/tests.rs": "use super::*;\n" }), []);
  assert.equal(testAttribute("    #[cfg(all(test, any(unix, windows)))]"), "    ");
});
test("any(test, ...), not(test) and a test nested below all() reach a product build and are refused", () => {
  for (const cfg of ["any(test, feature = \"x\")", "not(test)", "all(unix, any(test, feature = \"x\"))", "all(unix, not(test))", "all(feature = \"test\")", "all(unix), test"]) {
    assert.equal(testAttribute(`#[cfg(${cfg})]`), null, cfg);
    assert.deepEqual(judged({ "src/lib.rs": LIB }, { "src/lib.rs": LIB + BLOCK.replace("#[cfg(test)]", `#[cfg(${cfg})]`) }), ["src/lib.rs"], cfg);
  }
});

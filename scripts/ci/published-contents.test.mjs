import assert from "node:assert/strict";
import test from "node:test";
import { frozenContentProblems, globMatcher, isPackaged, packageGlobs, publishedVersions } from "./published-contents.mjs";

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

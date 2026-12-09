import assert from "node:assert/strict";
import test from "node:test";
import { frozenContentProblems, globMatcher, isPackaged, packageGlobs } from "./published-contents.mjs";

const manifest = (version, extra = "") => `[package]\nname = "rightkit-http"\nversion = "${version}"\n${extra}\n[dependencies]\nserde = "1"\n`;
const INCLUDE = 'include = ["src/**", "README.md", "CHANGELOG.md"]\n';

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

const run = (beforeVersion, afterVersion, files, published = { "rightkit-http": "0.4.0" }, extra = INCLUDE) => frozenContentProblems({
  changes: new Map([["crates/rightkit-http", files]]),
  before: new Map([["crates/rightkit-http", manifest(beforeVersion, extra)]]),
  after: new Map([["crates/rightkit-http", manifest(afterVersion, extra)]]),
  published,
});

test("a packaged change at a published version is refused, naming the files", () => {
  assert.deepEqual(run("0.4.0", "0.4.0", ["src/lib.rs", "tests/it.rs"]), [{ dir: "crates/rightkit-http", crate: "rightkit-http", version: "0.4.0", files: ["src/lib.rs"] }]);
});

test("a raised version, an unpublished version, a change outside the package, a new crate or an inherited raise passes", () => {
  assert.deepEqual(run("0.4.0", "0.4.1", ["src/lib.rs"]), []);
  assert.deepEqual(run("0.4.1", "0.4.1", ["src/lib.rs"]), []);
  assert.deepEqual(run("0.4.0", "0.4.0", ["tests/it.rs", "examples/demo.rs"]), []);
  assert.deepEqual(frozenContentProblems({ changes: new Map([["crates/rightkit-http", ["src/lib.rs"]]]), before: new Map(), after: new Map([["crates/rightkit-http", manifest("0.4.0")]]), published: { "rightkit-http": "0.4.0" } }), []);
  const inherited = `[package]\nname = "rightkit-http"\nversion.workspace = true\n`;
  const root = (v) => `[workspace.package]\nversion = "${v}"\n`;
  assert.deepEqual(frozenContentProblems({ changes: new Map([["crates/rightkit-http", ["src/lib.rs"]]]), before: new Map([["crates/rightkit-http", inherited]]), after: new Map([["crates/rightkit-http", inherited]]), beforeRoot: root("0.4.0"), afterRoot: root("0.4.1"), published: { "rightkit-http": "0.4.0" } }), []);
});

test("a file the old include list shipped and the new one drops still counts", () => {
  const problems = frozenContentProblems({
    changes: new Map([["crates/rightkit-http", ["data/table.json"]]]),
    before: new Map([["crates/rightkit-http", manifest("0.4.0", 'include = ["src/**", "data/**"]\n')]]),
    after: new Map([["crates/rightkit-http", manifest("0.4.0", 'include = ["src/**"]\n')]]),
    published: { "rightkit-http": "0.4.0" },
  });
  assert.deepEqual(problems.map((p) => p.files), [["data/table.json"]]);
});

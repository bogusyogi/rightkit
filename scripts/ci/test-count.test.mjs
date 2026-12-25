// The tests-ran count of the owner workflows: cargo's result lines, the npm runners' summaries, the test files, and the verdicts.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import {
  crateVerdict, holdsTest, namesOnlyOtherSystem, npmCounts, npmVerdict, packageTestFiles, rustCounts, rustFiles,
} from "./test-count.mjs";

const made = [];
const tmp = () => { const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-test-count-")); made.push(dir); return dir; };
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });
const put = (root, rel, text = "") => { fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true }); fs.writeFileSync(path.join(root, rel), text); };

test("rust: cargo's result lines are summed over every test program and doc test", () => {
  const text = [
    "running 3 tests",
    "test result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s",
    "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s",
    "test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s",
  ].join("\n");
  assert.deepEqual(rustCounts(text), { ran: 3, ignored: 1 });
  assert.deepEqual(rustCounts("error: could not compile"), { ran: 0, ignored: 0 }, "no result line is no test");
});

test("npm: node --test's TAP and spec summaries and vitest's Tests line are read; a summary with no passing test counts zero", () => {
  assert.deepEqual(npmCounts("# tests 5\n# pass 4\n# skipped 1\n# fail 0\n"), { ran: 4, ignored: 1 });
  assert.deepEqual(npmCounts("ℹ tests 2\nℹ pass 2\nℹ skipped 0\n"), { ran: 2, ignored: 0 });
  assert.deepEqual(npmCounts(" Test Files  1 passed (1)\n      Tests  3 passed (3)\n"), { ran: 3, ignored: 0 });
  assert.deepEqual(npmCounts("      Tests  2 skipped | 1 passed (3)\n"), { ran: 1, ignored: 2 });
  assert.deepEqual(npmCounts("# tests 0\n# pass 0\n"), { ran: 0, ignored: 0 });
  assert.deepEqual(npmCounts("No test files found, exiting with code 1\n"), { ran: 0, ignored: 0 }, "a runner that found no file prints no pass line");
});

test("a test is a #[test], a path to test, an rstest, or a doc test that runs; a doc block marked text is no test", () => {
  assert.equal(holdsTest("#[test]\nfn a() {}"), true);
  assert.equal(holdsTest("#[tokio::test(flavor = \"multi_thread\")]\nasync fn a() {}"), true);
  assert.equal(holdsTest("#[rstest]\nfn a() {}"), true);
  assert.equal(holdsTest("/// ```\n/// assert!(true);\n/// ```\nfn a() {}"), true);
  assert.equal(holdsTest("/// ```text\n/// a diagram\n/// ```\nfn a() {}"), false);
  assert.equal(holdsTest("#[test_case]\nfn a() {}"), false, "test_case is not the test attribute");
  assert.equal(holdsTest("fn a() {}"), false);
});

test("a file is for another system only when it names a platform and not this system's code", () => {
  assert.equal(namesOnlyOtherSystem("#[cfg(windows)]\n#[test]\nfn a() {}", "linux"), true);
  assert.equal(namesOnlyOtherSystem("#[cfg(target_os = \"macos\")]\n#[test]\nfn a() {}", "linux"), true);
  assert.equal(namesOnlyOtherSystem("#[cfg(unix)]\n#[test]\nfn a() {}", "linux"), false, "unix names linux as well");
  assert.equal(namesOnlyOtherSystem("#[cfg(windows)]\n#[test]\nfn a() {}", "windows"), false);
  assert.equal(namesOnlyOtherSystem("#[test]\nfn a() {}", "linux"), false, "a test that names no platform runs everywhere");
  assert.throws(() => namesOnlyOtherSystem("", "solaris"), /unknown system/);
});

test("a crate with no test ran red on its system, unless every test file is for another system, and a crate with no test is not red", () => {
  const plain = { path: "crates/x/src/lib.rs", text: "#[test]\nfn a() {}" };
  const windowsOnly = { path: "crates/x/src/win.rs", text: "#[cfg(windows)]\n#[test]\nfn w() {}" };
  assert.match(crateVerdict({ system: "linux", holders: [plain], ran: 0 }).red, /^no test ran on linux; test files without other-system code: crates\/x\/src\/lib\.rs$/);
  assert.equal(crateVerdict({ system: "linux", holders: [windowsOnly], ran: 0 }).red, null);
  assert.match(crateVerdict({ system: "linux", holders: [windowsOnly], ran: 0 }).note, /every test file is for another system: crates\/x\/src\/win\.rs/);
  assert.match(crateVerdict({ system: "linux", holders: [plain, windowsOnly], ran: 0 }).red, /crates\/x\/src\/lib\.rs/, "one file without other-system code keeps it red");
  assert.equal(crateVerdict({ system: "linux", holders: [], ran: 0 }).red, null, "no test in the sources is nothing to run");
  assert.equal(crateVerdict({ system: "linux", holders: [plain], ran: 4 }).red, null);
});

test("a package with no test file has no tests; a package whose summary counts no passing test ran no test", () => {
  assert.equal(npmVerdict({ hasTestFiles: false, ran: 0 }).red, "has no tests: no test file is in the package");
  assert.equal(npmVerdict({ hasTestFiles: true, ran: 0 }).red, "no test ran: the test runner's summary counts no passing test");
  assert.equal(npmVerdict({ hasTestFiles: true, ran: 2 }).red, null);
});

test("the test files of a package and the Rust sources of a crate skip the build folders", () => {
  const root = tmp();
  put(root, "a.test.mjs", "");
  put(root, "test/b.mjs", "");
  put(root, "src/index.ts", "");
  put(root, "node_modules/x/y.test.mjs", "");
  put(root, "dist/c.test.js", "");
  assert.deepEqual(packageTestFiles(root).map((f) => path.relative(root, f)).sort(), ["a.test.mjs", "test/b.mjs"]);
  put(root, "src/lib.rs", "");
  put(root, "build.rs", "");
  put(root, "target/debug/gen.rs", "");
  assert.deepEqual(rustFiles(root).map((f) => path.relative(root, f)).sort(), ["build.rs", "src/lib.rs"]);
});

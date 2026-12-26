// The tests-ran count of the owner workflows: cargo's result lines, the npm runners' summaries, the test files, and the verdicts.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import { fileURLToPath } from "node:url";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import {
  crateVerdict, holdsTest, modulesOfOtherSystems, namesOnlyOtherSystem, npmCounts, npmVerdict, packageTestFiles, rustCounts, rustFiles,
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

test("rust: with --show-output a test's printed text is not cargo's, so a result line it prints is not counted", () => {
  const text = [
    "running 1 test",
    "test prints_a_result ... ok",
    "",
    "successes:",
    "",
    "---- prints_a_result stdout ----",
    "test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
    "",
    "successes:",
    "    prints_a_result",
    "",
    "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s",
  ].join("\n");
  assert.deepEqual(rustCounts(text), { ran: 1, ignored: 0 }, "the printed 9 is not a result; cargo's 1 is");
  const failing = [
    "failures:",
    "---- fails_here stdout ----",
    "test result: ok. 7 passed; 0 failed; 0 ignored",
    "",
    "failures:",
    "    fails_here",
    "",
    "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out",
  ].join("\n");
  assert.deepEqual(rustCounts(failing), { ran: 0, ignored: 0 }, "a failed test's printed line is not counted, and a FAILED result counts no pass");
});

test("npm: a summary in colour codes is read as its plain text: vitest's 92 passed tests are counted, not none", () => {
  const coloured = "\u001b[32m92 passed\u001b[39m";
  assert.deepEqual(npmCounts(`      Tests  ${coloured}\u001b[90m (92)\u001b[39m\n`), { ran: 92, ignored: 0 });
  assert.deepEqual(npmCounts(coloured), { ran: 0, ignored: 0 }, "a bare coloured phrase, with no Tests line, is not a summary");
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
  assert.deepEqual(packageTestFiles(root).map((f) => path.relative(root, f)).sort(), ["a.test.mjs", path.join("test", "b.mjs")]);
  put(root, "src/lib.rs", "");
  put(root, "build.rs", "");
  put(root, "target/debug/gen.rs", "");
  assert.deepEqual(rustFiles(root).map((f) => path.relative(root, f)).sort(), ["build.rs", path.join("src", "lib.rs")]);
});

const TEST_COUNT = fileURLToPath(new URL("./test-count.mjs", import.meta.url));
const cli = (...args) => spawnSync(process.execPath, [TEST_COUNT, ...args], { encoding: "utf8", env: { ...process.env, GITHUB_STEP_SUMMARY: "" } });

test("a crate with no test in its sources is a note, not a red; a folder that is not there holds no Rust file", () => {
  assert.deepEqual(crateVerdict({ system: "linux", holders: [], ran: 0 }), { red: null, note: "the crate's sources hold no test" });
  assert.deepEqual(rustFiles(path.join(os.tmpdir(), "rk-no-such-crate-folder")), []);
});

test("the command counts a crate's run from its file: a crate with tests that ran none is red, and no arguments print the usage", () => {
  const crate = cli("crate", "rightkit-fs", "linux", path.join(os.tmpdir(), "rk-test-count-no-such-file.txt"));
  assert.equal(crate.status, 1);
  assert.match(crate.stdout, /^rightkit-fs on linux: tests ran: 0 \(ignored 0\)$/m);
  assert.match(crate.stdout, /::error::no test ran on linux/);
  const none = cli();
  assert.equal(none.status, 1);
  assert.match(none.stderr, /usage: test-count\.mjs crate/);
});

test("the command counts an npm package's run: a package with test files whose run counts none is red for that, and one with no test file for having none", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-test-count-"));
  try {
    const pkg = path.join(dir, "pkg");
    fs.mkdirSync(pkg);
    fs.writeFileSync(path.join(pkg, "x.test.mjs"), "");
    const run = cli("npm", pkg, path.join(dir, "out.txt"));
    assert.equal(run.status, 1);
    assert.match(run.stdout, /tests ran: 0/);
    assert.match(run.stdout, /::error::no test ran:/);
    const bare = path.join(dir, "bare");
    fs.mkdirSync(bare);
    assert.match(cli("npm", bare, path.join(dir, "out.txt")).stdout, /::error::has no tests:/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("a module that its parent compiles for another system only is for that system, with everything below it", () => {
  const files = [
    { path: "crates/x/src/lib.rs", text: "#[cfg(windows)]\nmod accent;\n#[cfg(target_os = \"macos\")]\n#[allow(dead_code)]\npub(crate) mod dock;\nmod shared;\n#[cfg(unix)]\nmod lock;\n#[cfg(not(windows))]\nmod other;\n" },
    { path: "crates/x/src/accent.rs", text: "mod inner;\n#[test]\nfn a() {}\n" },
    { path: "crates/x/src/accent/inner.rs", text: "#[test]\nfn b() {}\n" },
    { path: "crates/x/src/dock/mod.rs", text: "#[test]\nfn c() {}\n" },
    { path: "crates/x/src/shared.rs", text: "" }, { path: "crates/x/src/lock.rs", text: "" }, { path: "crates/x/src/other.rs", text: "" },
  ];
  assert.deepEqual([...modulesOfOtherSystems(files, "linux")].sort(), ["crates/x/src/accent.rs", "crates/x/src/accent/inner.rs", "crates/x/src/dock/mod.rs"]);
  assert.deepEqual([...modulesOfOtherSystems(files, "windows")].sort(), ["crates/x/src/dock/mod.rs"], "a unix module is not judged by this rule");
  const whole = [{ path: "crates/y/src/lib.rs", text: "#![cfg(windows)]\nmod a;\n" }, { path: "crates/y/src/a.rs", text: "#[test]\nfn a() {}\n" }];
  assert.deepEqual([...modulesOfOtherSystems(whole, "linux")].sort(), ["crates/y/src/a.rs", "crates/y/src/lib.rs"]);
  const holders = [files[1], files[2]];
  assert.equal(crateVerdict({ system: "linux", holders, ran: 0, elsewhere: modulesOfOtherSystems(files, "linux") }).red, null);
  assert.match(crateVerdict({ system: "linux", holders: [...holders, { path: "crates/x/src/shared.rs", text: "#[test]\nfn s() {}\n" }], ran: 0, elsewhere: modulesOfOtherSystems(files, "linux") }).red, /shared\.rs/);
});

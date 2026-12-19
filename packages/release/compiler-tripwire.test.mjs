// The tripwire is tested by running it: real launchers on a real PATH, started the ways a hook script would start a compiler.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { TRIPWIRE_ENV, TRIPWIRE_EXIT, armCompilerTripwire, createCompilerTripwire, tripwireActive, tripwireEnvironment, tripwireForRun, tripwireNames } from "./compiler-tripwire.mjs";
import { main, realTool, rustcQuestion, tripwireDecision } from "./compiler-tripwire-stub.mjs";

const posix = process.platform !== "win32";
// A folder of fake "real" tools that say what they were asked, standing in for the toolchain behind the tripwire.
function scene() {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-tripwire-test-")));
  const real = path.join(dir, "real");
  fs.mkdirSync(real);
  for (const name of ["cargo", "rustc"]) {
    const file = path.join(real, posix ? name : `${name}.cmd`);
    fs.writeFileSync(file, posix ? `#!/bin/sh\necho "real ${name} $*"\n` : `@echo real ${name} %*\r\n`);
    if (posix) fs.chmodSync(file, 0o755);
  }
  const base = { ...process.env, PATH: [real, process.env.PATH].join(path.delimiter) };
  delete base[TRIPWIRE_ENV]; delete base.RUSTC_WRAPPER;
  const wire = createCompilerTripwire({ env: base, tmp: dir });
  const env = { ...base, ...wire.env };
  const shell = (line) => spawnSync(line, { shell: true, env, encoding: "utf8", windowsHide: true });
  return { dir, real, wire, env, shell, done: () => fs.rmSync(dir, { recursive: true, force: true }) };
}

test("a compiler started by name from a shell, a chained line or a nested script exits 126 and says why", () => {
  const s = scene();
  try {
    for (const line of ["cargo build --release", "rustc main.rs", "cd . && cargo build", "true; rustdoc src/lib.rs"].filter((l) => posix || !l.startsWith("true"))) {
      const r = s.shell(line);
      assert.equal(r.status, TRIPWIRE_EXIT, `${line}: ${r.stderr}`);
      assert.match(r.stderr, /was started while signing or uploading .*Nothing compiles here: the build is the gate's `right-release build-app` step/);
      assert.doesNotMatch(r.stdout, /^real /m, `${line} never reached the real tool`);
    }
    if (posix) {
      // What an app's postSign or preSeal hook would be: a script that calls another script that calls cargo.
      const inner = path.join(s.dir, "inner.sh"); fs.writeFileSync(inner, "#!/bin/sh\ncargo build --release\n"); fs.chmodSync(inner, 0o755);
      const outer = path.join(s.dir, "hook.sh"); fs.writeFileSync(outer, `#!/bin/sh\n"${inner}"\n`); fs.chmodSync(outer, 0o755);
      const r = spawnSync(outer, [], { env: s.env, encoding: "utf8" });
      assert.equal(r.status, TRIPWIRE_EXIT);
      assert.match(r.stderr, /cargo was started while signing or uploading \(cargo build --release\)/);
      assert.equal(s.shell("swiftc main.swift").status, TRIPWIRE_EXIT);
    }
  } finally { s.done(); }
});

test("a question that compiles nothing is answered by the real tool behind the tripwire", () => {
  const s = scene();
  try {
    for (const [line, said] of [["cargo metadata --format-version 1 --no-deps", /^real cargo metadata --format-version 1 --no-deps/m], ["cargo --version", /^real cargo --version/m], ["rustc -vV", /^real rustc -vV/m]]) {
      const r = s.shell(line);
      assert.equal(r.status, 0, `${line}: ${r.stderr}`);
      assert.match(r.stdout, said);
    }
  } finally { s.done(); }
});

test("RUSTC_WRAPPER names a launcher, so a cargo found by its full path still cannot compile", () => {
  const s = scene();
  try {
    const realRustc = path.join(s.real, posix ? "rustc" : "rustc.cmd");
    // Cargo runs `$RUSTC_WRAPPER <rustc> <arguments>`: a compile is refused, its own probes are answered.
    const compile = spawnSync(s.env.RUSTC_WRAPPER, [realRustc, "--crate-name", "app", "--edition=2021", "src/main.rs"], { env: s.env, encoding: "utf8", shell: !posix, windowsHide: true });
    assert.equal(compile.status, TRIPWIRE_EXIT, compile.stderr);
    assert.match(compile.stderr, /rustc was started while signing or uploading/);
    const probe = spawnSync(s.env.RUSTC_WRAPPER, [realRustc, "-vV"], { env: s.env, encoding: "utf8", shell: !posix, windowsHide: true });
    assert.equal(probe.status, 0, probe.stderr);
    assert.match(probe.stdout, /^real rustc -vV/m);
    const targetInfo = spawnSync(s.env.RUSTC_WRAPPER, [realRustc, "-", "--crate-name", "___", "--print=file-names", "--print=cfg"], { env: s.env, encoding: "utf8", shell: !posix, windowsHide: true });
    assert.equal(targetInfo.status, 0, targetInfo.stderr);
  } finally { s.done(); }
});

test("what counts as a question: version and target probes pass, a crate, a link question and every other cargo command do not", () => {
  assert.equal(rustcQuestion(["-vV"]), true);
  assert.equal(rustcQuestion(["-", "--crate-name", "___", "--print=file-names"]), true);
  assert.equal(rustcQuestion(["--print", "sysroot"]), true);
  assert.equal(rustcQuestion(["--crate-name", "app", "src/main.rs"]), false);
  assert.equal(rustcQuestion(["--crate-name", "app", "--print=file-names", "src/main.rs"]), false);
  assert.equal(rustcQuestion(["-", "--crate-name", "___", "--print=native-static-libs"]), false);
  assert.equal(rustcQuestion([]), false);
  // A question word does not turn a compile into a question: an input file or an output makes it a compile.
  assert.equal(rustcQuestion(["main.rs", "-o", "--version"]), false, "--version here is the output file's name");
  assert.equal(rustcQuestion(["--version", "main.rs"]), false);
  assert.equal(rustcQuestion(["-vV", "--out-dir", "out"]), false);
  assert.equal(rustcQuestion(["--crate-name=app", "--print=cfg"]), false);
  assert.equal(rustcQuestion(["--print", "cfg", "--target", "aarch64-apple-darwin"]), true, "a flag's value is not an input file");
  for (const args of [["build"], ["+stable", "build"], ["check"], ["test"], ["run"], ["install", "x"], ["tauri", "build"], ["rustc"], []]) assert.equal(tripwireDecision("cargo", args).pass, false, args.join(" "));
  for (const args of [["metadata", "--no-deps"], ["+stable", "metadata"], ["--version"], ["locate-project"]]) assert.equal(tripwireDecision("cargo", args).pass, true, args.join(" "));
  for (const name of ["rustdoc", "swiftc", "cl", "link", "anything"]) assert.equal(tripwireDecision(name, ["--version"]).pass, false, name);
  assert.equal(tripwireDecision("rustc-wrapper", ["/x/rustc"]).pass, false, "a wrapper call with no arguments is not a question");
});

test("the real tool is the first one on PATH outside the tripwire folder; with none, a question is refused too", () => {
  const s = scene();
  try {
    assert.equal(realTool("cargo", { env: s.env }), path.join(s.real, posix ? "cargo" : "cargo.cmd"));
    const lines = [];
    const alone = { ...s.env, PATH: s.wire.dir, Path: s.wire.dir };
    assert.equal(main(["cargo", "metadata"], { env: alone, err: (l) => lines.push(l), run: () => assert.fail("nothing is started") }), TRIPWIRE_EXIT);
    assert.match(lines[0], /cargo was started while signing or uploading/);
  } finally { s.done(); }
});

test("arming changes PATH, RUSTC_WRAPPER and the tripwire's own name only; disarming puts them back and removes the folder", () => {
  const env = { PATH: "/usr/bin:/bin", RUSTC_WRAPPER: "sccache", HOME: "/home/x" };
  const disarm = armCompilerTripwire({ env, platform: "linux" });
  const dir = env[TRIPWIRE_ENV];
  assert.ok(tripwireActive(env) && fs.existsSync(path.join(dir, "cargo")));
  assert.equal(env.PATH, `${dir}:/usr/bin:/bin`);
  assert.equal(env.RUSTC_WRAPPER, path.join(dir, "rustc-wrapper"));
  assert.deepEqual(Object.keys(tripwireEnvironment(env)).sort(), ["PATH", "RUSTC_WRAPPER", TRIPWIRE_ENV].sort());
  assert.equal(armCompilerTripwire({ env, platform: "linux" })(), undefined, "a second arm is a no-op and its disarm removes nothing");
  assert.ok(fs.existsSync(dir));
  disarm();
  assert.deepEqual(env, { PATH: "/usr/bin:/bin", RUSTC_WRAPPER: "sccache", HOME: "/home/x" });
  assert.equal(fs.existsSync(dir), false);
  assert.deepEqual(tripwireEnvironment(env), {});
});

test("the launchers are the named compilers of the system: MSVC's cl and link on Windows only, swiftc elsewhere", () => {
  assert.deepEqual(tripwireNames("win32"), ["cargo", "rustc", "rustdoc", "cl", "link", "rustc-wrapper"]);
  assert.deepEqual(tripwireNames("darwin"), ["cargo", "rustc", "rustdoc", "swiftc", "rustc-wrapper"]);
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-tripwire-win-")));
  try {
    const wire = createCompilerTripwire({ env: { Path: "C:\\Windows" }, platform: "win32", tmp: dir, node: "C:\\node\\node.exe", stub: "C:\\rk\\compiler-tripwire-stub.mjs" });
    assert.deepEqual(fs.readdirSync(wire.dir).sort(), ["cargo.cmd", "cl.cmd", "link.cmd", "rustc-wrapper.cmd", "rustc.cmd", "rustdoc.cmd"]);
    assert.equal(wire.env.Path, `${wire.dir};C:\\Windows`);
    assert.match(fs.readFileSync(path.join(wire.dir, "cl.cmd"), "utf8"), /^@echo off\r\n"C:\\node\\node\.exe" "C:\\rk\\compiler-tripwire-stub\.mjs" cl %\*\r\nexit \/b %errorlevel%\r\n$/);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("once a run knows its half the decision stands: a target that still builds the old way is never re-armed by a later config load", () => {
  let armed = 0;
  let live = 0;
  const arm = () => { armed += 1; live += 1; return () => { live -= 1; }; };
  // A target that keeps the one-command flow: armed for the config import, dropped, and not armed again when the config loads again.
  const old = tripwireForRun({ arm });
  old.beforeDecision();
  assert.equal(old.armed, true);
  old.beforeDecision();
  assert.equal(armed, 1, "one arm while undecided");
  old.drop();
  old.beforeDecision();
  old.beforeDecision();
  assert.deepEqual([old.armed, live, armed], [false, 0, 1], "its build can start its compiler");
  // The sign half: re-armed on the cleaned environment, and it stays armed however often the config loads again.
  armed = 0; live = 0;
  const order = [];
  const sign = tripwireForRun({ arm: () => { order.push("arm"); return arm(); } });
  sign.beforeDecision();
  sign.keep(() => order.push("reset"));
  sign.beforeDecision();
  assert.deepEqual(order, ["arm", "reset", "arm"], "the environment is cleaned between the two arms");
  assert.deepEqual([sign.armed, live], [true, 1]);
});

test("with the folder's environment name stripped (the gate does), a launcher on PATH is still never taken for the real tool", { skip: !posix }, () => {
  const s = scene();
  try {
    const { [TRIPWIRE_ENV]: _gone, ...stripped } = s.env;
    assert.equal(realTool("cargo", { env: stripped }), path.join(s.real, "cargo"), "the launcher folder is first on PATH and is skipped by its content");
  } finally { s.done(); }
});

import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { resolveTargetRoot } from "./cargo-target.mjs";

const cli = fileURLToPath(new URL("./cli/right-release.mjs", import.meta.url));
const gate = fileURLToPath(new URL("./bin/rightkit-gate.mjs", import.meta.url));
const run = (file, args, cwd) => {
  const r = spawnSync(process.execPath, [file, ...args], { cwd, encoding: "utf8", windowsHide: true });
  assert.ifError(r.error);
  return { status: r.status, stdout: r.stdout, stderr: r.stderr };
};
test("right-release check and rightkit-gate check answer the rule list and a bad rule tier the same way, with no gate", () => {
  for (const args of [["--list"], ["--rule-tier", "bad"]]) {
    assert.deepEqual(run(cli, ["check", ...args], process.cwd()), run(gate, ["check", ...args], process.cwd()));
  }
});
test("rightkit-gate check --list and a bad --rule-tier are answered with no gate asked; every other check goes to the Go gate (127)", (t) => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-check-list-"));
  t.after(() => fs.rmSync(tmp, { recursive: true, force: true }));
  // A host with no gate: the managed RustRight folder (LOCALAPPDATA on Windows, HOME on macOS) is an empty temporary one, and
  // no gate or hosted-CI variable is passed on. Whatever reaches the door stops there with 2 and says so.
  const bare = { ...process.env, LOCALAPPDATA: path.join(tmp, "AppData", "Local"), HOME: tmp, USERPROFILE: tmp };
  for (const name of ["RK_GATE", "GATE_HOME", "GITHUB_ACTIONS", "RUNNER_TEMP"]) delete bare[name];
  const noGate = (args) => {
    const r = spawnSync(process.execPath, [gate, "check", ...args], { cwd: process.cwd(), encoding: "utf8", windowsHide: true, env: bare });
    assert.ifError(r.error);
    return { status: r.status, stdout: r.stdout, stderr: r.stderr };
  };
  const list = noGate(["--list"]);
  assert.equal(list.status, 0, list.stderr);
  assert.match(list.stdout, /^eol-policy \(G04\) compile$/m, "the rule list is printed");
  assert.deepEqual(noGate(["--list", "--commit", "HEAD"]), list, "a list is a list whatever else is asked");
  for (const args of [["--rule-tier", "bad"], ["--rule-tier"], ["--rule-tier", "compile", "--rule-tier", "release"]]) {
    const bad = noGate(args);
    assert.equal(bad.status, 2, args.join(" "));
    assert.match(bad.stderr, /^rightkit-gate: check (--rule-tier must be compile,|requires exactly one value for --rule-tier)/, args.join(" "));
    assert.doesNotMatch(bad.stderr, /RustRight gate/, `${args.join(" ")}: the gate was not asked`);
  }
  const release = noGate(["--rule-tier", "release"]);
  assert.equal(release.status, 2);
  assert.match(release.stderr, /^rightkit-gate: --rule-tier release is not supported by the door: /, "release is refused with the door's sentence");
  assert.doesNotMatch(release.stderr, /not installed/, "refused before a gate is looked for");
  for (const args of [[], ["--commit", "HEAD"], ["--rule-tier", "compile"]]) {
    const door = noGate(args);
    assert.equal(door.status, 2, `check ${args.join(" ")}`);
    assert.match(door.stderr, /the RustRight gate is not installed on this host/, `check ${args.join(" ")} goes to the Go gate`);
  }
  // The flags of the old gate are not the door's: it refuses them before it looks for a gate (RK-01).
  for (const [args, flag] of [[["--full-a", "--rule-tier", "compile", "--commit", "HEAD"], "--full-a"], [["--only", "eol-policy"], "--only"]]) {
    const door = noGate(args);
    assert.equal(door.status, 2, `check ${args.join(" ")}`);
    assert.match(door.stderr, new RegExp(`^rightkit-gate: ${flag} is not supported by the door`, "m"), `check ${args.join(" ")}`);
    assert.doesNotMatch(door.stderr, /not installed/, `check ${args.join(" ")}: refused before a gate is looked for`);
  }
});
test("both hook entry points retire only RightKit hooks, restore foreign hooks and remove the retired agent hook idempotently", (t) => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "rk-hook-extract-"));
  t.after(() => fs.rmSync(tmp, { recursive: true, force: true }));
  const results = [];
  for (const [name, file, args] of [["old", gate, ["install-hook"]], ["new", cli, ["hooks", "install"]]]) {
    const root = path.join(tmp, name); fs.mkdirSync(root);
    const git = (...a) => {
      const r = spawnSync("git", a, { cwd: root, encoding: "utf8" }); assert.equal(r.status, 0, r.stderr);
    };
    git("init", "-q"); git("config", "--local", "core.hooksPath", ".githooks");
    fs.mkdirSync(path.join(root, ".githooks"));
    const hook = (n, s) => fs.writeFileSync(path.join(root, ".githooks", n), s);
    hook("pre-commit", "#!/bin/sh\n# rightkit-ownership-precommit v1\n");
    hook("pre-commit.rightkit-foreign", "#!/bin/sh\necho foreign\n");
    hook("pre-push", "#!/bin/sh\n# Mandatory local gate before every push (rightkit-gate install-hook). Never bypass with --no-verify.\n");
    const custom = { type: "command", command: "node scripts/check.mjs" };
    fs.mkdirSync(path.join(root, ".claude"));
    fs.writeFileSync(path.join(root, ".claude/settings.json"), JSON.stringify({ hooks: { PreToolUse: [
      { matcher: "Bash", hooks: [{ type: "command", command: "node -e \"require(require('node:path').join(process.env.CLAUDE_PROJECT_DIR, 'node_modules/@rightkit/release/bin/rightkit-agent-hook.mjs'))\"" }, custom] },
    ] } }));
    const first = run(file, args, root); assert.equal(first.status, 0, first.stderr);
    assert.equal(fs.readFileSync(path.join(root, ".githooks/pre-commit"), "utf8"), "#!/bin/sh\necho foreign\n");
    assert.equal(fs.existsSync(path.join(root, ".githooks/pre-push")), false);
    const settings = fs.readFileSync(path.join(root, ".claude/settings.json"), "utf8");
    assert.doesNotMatch(settings, /rightkit-agent-hook/);
    assert.deepEqual(JSON.parse(settings), { hooks: { PreToolUse: [{ matcher: "Bash", hooks: [custom] }] } });
    const second = run(file, args, root); assert.equal(second.status, 0, second.stderr);
    assert.equal(fs.readFileSync(path.join(root, ".claude/settings.json"), "utf8"), settings);
    results.push({ first, second, settings });
  }
  assert.deepEqual(results[0], results[1]);
});
test("cargo-target consumer contract returns an absolute target path", () => {
  const root = path.resolve(os.tmpdir(), "rk-consumer-target");
  assert.equal(resolveTargetRoot(path.join(root, "Cargo.toml"), { execFileSync: (cmd, args) => {
    assert.equal(cmd, "cargo"); assert.ok(args.includes("--manifest-path"));
    return JSON.stringify({ target_directory: path.join(root, "target") });
  } }), path.join(root, "target"));
});

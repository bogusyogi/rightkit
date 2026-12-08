import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { main, GATE_SELF } from "./bin/rightkit-gate.mjs";
import { runReleaseCheck } from "./gate/legacy-main.mjs";
import { resolveTargetRoot } from "./cargo-target.mjs";

const cli = fileURLToPath(new URL("./cli/right-release.mjs", import.meta.url));
const gate = fileURLToPath(new URL("./bin/rightkit-gate.mjs", import.meta.url));
const run = (file, args, cwd) => {
  const r = spawnSync(process.execPath, [file, ...args], { cwd, encoding: "utf8", windowsHide: true });
  assert.ifError(r.error);
  return { status: r.status, stdout: r.stdout, stderr: r.stderr };
};
test("release check keeps gate list, rule-tier validation, and full Class A dispatch", async () => {
  for (const args of [["--list"], ["--rule-tier", "bad"]]) {
    assert.deepEqual(run(cli, ["check", ...args], process.cwd()), run(gate, ["check", ...args], process.cwd()));
  }
  for (const args of [["--full-a", "--rule-tier", "bad"], ["--only", "eol-policy"]]) {
    const invoke = async (call) => {
      const lines = [];
      const status = await call(args, { [GATE_SELF]: true, appCheck: async () => 0, out: (s) => lines.push(String(s).replace(/^\S+Z /, "")), err: (s) => lines.push(String(s).replace(/^\S+Z /, "")), classA: false });
      return { status, lines };
    };
    assert.deepEqual(await invoke(runReleaseCheck), await invoke((a, io) => main(["check", ...a], io)));
  }
});
test("both hook entry points retire only RightKit hooks, restore foreign hooks and register agent hook idempotently", (t) => {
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
    const first = run(file, args, root); assert.equal(first.status, 0, first.stderr);
    assert.equal(fs.readFileSync(path.join(root, ".githooks/pre-commit"), "utf8"), "#!/bin/sh\necho foreign\n");
    assert.equal(fs.existsSync(path.join(root, ".githooks/pre-push")), false);
    const settings = fs.readFileSync(path.join(root, ".claude/settings.json"), "utf8");
    assert.match(settings, /rightkit-agent-hook/);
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

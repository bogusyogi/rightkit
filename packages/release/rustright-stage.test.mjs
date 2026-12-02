// rightkit#1993: `right-release rustright-stage` runs RustRight's own stage scripts (which stage the watchdog and check the gate output
// through rustright-install gate-output) instead of a drifting copy of their steps.
import assert from "node:assert/strict";
import path from "node:path";
import test from "node:test";
import { cutoverCommand, parseRustrightStageArgs, stageCommand, stageRustright } from "./rustright-stage.mjs";

const repo = path.resolve("/rr");
const scratch = path.resolve("/scratch/rr");

test("Windows: xps-stage.ps1 with the scratch and RightKit's signer; the cutover script gets -ConfigNext and -Apply", () => {
  const opts = parseRustrightStageArgs(["--repo", repo, "--scratch", scratch, "--cutover", "--apply", "--config-next", path.resolve("/c/next.json")], { platform: "win32" });
  const stage = stageCommand(opts, { platform: "win32", signer: "S" });
  assert.equal(stage.command, "pwsh");
  assert.deepEqual(stage.args, ["-NoProfile", "-NonInteractive", "-File", path.join(repo, "tools", "install", "xps-stage.ps1"), "-Scratch", scratch, "-Signer", "S"]);
  assert.deepEqual(cutoverCommand("C.ps1", opts, { platform: "win32" }).args, ["-NoProfile", "-NonInteractive", "-File", "C.ps1", "-ConfigNext", path.resolve("/c/next.json"), "-Apply"]);
  assert.ok(stageCommand({ ...opts, splitControlRoot: true }, { platform: "win32", signer: "S" }).args.includes("-SplitControlRoot"));
});

test("macOS: mac-local-stage.sh with the scratch; the cutover script gets --config-next and --apply; no split migration", () => {
  const opts = parseRustrightStageArgs(["--repo", repo, "--scratch", scratch, "--cutover"], { platform: "darwin" });
  const stage = stageCommand(opts, { platform: "darwin" });
  assert.deepEqual([stage.command, ...stage.args], ["/bin/bash", path.join(repo, "tools", "install", "mac-local-stage.sh"), scratch]);
  assert.deepEqual(cutoverCommand("c.sh", { ...opts, apply: true }, { platform: "darwin" }).args, ["c.sh", "--apply"]);
  assert.throws(() => stageCommand({ ...opts, splitControlRoot: true }, { platform: "darwin" }), /Windows migration/);
  assert.throws(() => stageCommand(opts, { platform: "linux" }), /macOS or Windows/);
});

test("the stage runs the script once, reads staged= and cutover=, and runs the cutover only when asked", () => {
  const calls = [];
  const run = (command, args) => {
    calls.push([command, ...args]);
    if (args.some((a) => a.endsWith("xps-stage.ps1"))) return { status: 0, stdout: "gate compile: receipt=r\nstaged=D:\\.rustright\\runtime.next\ncutover=D:\\s\\xps-cutover-abc1234.ps1\n", stderr: "" };
    return { status: 0 };
  };
  const deps = { run, platform: "win32", log: () => {}, exists: () => true, mkdir: () => {}, signer: "S" };
  const staged = stageRustright(parseRustrightStageArgs(["--repo", repo, "--scratch", scratch], { platform: "win32" }), deps);
  assert.deepEqual(staged, { staged: "D:\\.rustright\\runtime.next", cutoverScript: "D:\\s\\xps-cutover-abc1234.ps1", cutoverStatus: null });
  assert.equal(calls.length, 1, "no cutover without --cutover");
  const cut = stageRustright(parseRustrightStageArgs(["--repo", repo, "--scratch", scratch, "--cutover"], { platform: "win32" }), deps);
  assert.equal(cut.cutoverStatus, 0);
  assert.deepEqual(calls.at(-1), ["pwsh", "-NoProfile", "-NonInteractive", "-File", "D:\\s\\xps-cutover-abc1234.ps1"], "a dry run: no -Apply");
});

test("refusals: a checkout without the script, a failing script, a script that names no staged path; --apply needs --cutover", () => {
  const base = { platform: "win32", log: () => {}, mkdir: () => {}, signer: "S" };
  const opts = parseRustrightStageArgs(["--repo", repo, "--scratch", scratch], { platform: "win32" });
  assert.throws(() => stageRustright(opts, { ...base, exists: () => false, run: () => assert.fail("not run") }), /not a RustRight checkout/);
  assert.throws(() => stageRustright(opts, { ...base, exists: () => true, run: () => ({ status: 1, stdout: "", stderr: "no gate compile output vouched for HEAD" }) }), /xps-stage\.ps1 failed \(exit 1\): no gate compile output/);
  assert.throws(() => stageRustright(opts, { ...base, exists: () => true, run: () => ({ status: 0, stdout: "cutover=x\n", stderr: "" }) }), /no staged= line/);
  assert.throws(() => parseRustrightStageArgs(["--apply"]), /--apply belongs to --cutover/);
});

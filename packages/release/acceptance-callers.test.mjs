import assert from "node:assert/strict";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { APP_CALLERS, callerListProblems, FAIL, judgeCallers, PASS } from "./acceptance-callers.mjs";
import { parseDoorArgs, wantsGoGate } from "./gate/go-door.mjs";

const SHA = "9da554ea136a70b7a82fb466ca7e00e0fd85ce37";
const defs = {
  callers: [
    { id: "ci", file: "ci.yml", kind: "exit0", marker: "rightkit-gate check --repo .", args: ["check", "--commit", "{sha}"], repo: "app" },
    { id: "admit", file: "admit.mjs", kind: "admission", marker: "--full-a", verdictExport: "gateVerdict", args: ["check", "--full-a"], refuseArgs: ["check"], repo: "rightkit" },
  ],
  namesOnly: { "notes.md": "a note" },
};
const files = { "ci.yml": "run: rightkit-gate check --repo . --commit x", "admit.mjs": "const c = `check --full-a`;" };
const list = (over = {}) => callerListProblems(defs, "/repo", { files: Object.keys({ ...files, "notes.md": 1, ...over.extra }), read: (f) => { const t = (over.files ?? files)[f]; if (t === undefined) throw new Error("gone"); return t; } });
const gateVerdict = (r) => { if (r.status !== 0 || !/class A (scoped|full) pass/.test(r.stdout) || /PARTIAL/.test(r.stdout)) throw new Error("refused"); };
const gate = (answers) => (c, args) => ({ sha: SHA, args, ...(answers[args.join(" ")] ?? { status: 0, stdout: "" }), stderr: "", error: null });
const full = { status: 0, stdout: "rightkit-gate: class A full pass: 9 deterministic check(s)" };
const partial0 = { status: 0, stdout: "rightkit-gate: class A content pass: 9\nrightkit-gate: PARTIAL: 3 executing check(s) did not run" };

test("AA20 passes when every caller gets the answer its rule needs", async () => {
  const r = await judgeCallers(defs, "/repo", { run: gate({ "check --full-a": full, check: partial0 }), verdictOf: async () => gateVerdict, listProblems: list() });
  assert.equal(r.verdict, PASS, r.why);
});

test("AA20 fails on rightkit#1695: a plain check that exits 3 breaks an exit-0 caller", async () => {
  const r = await judgeCallers(defs, "/repo", { run: gate({ "check --commit {sha}": { status: 3, stdout: "PARTIAL" }, "check --full-a": full, check: partial0 }), verdictOf: async () => gateVerdict, listProblems: [] });
  assert.equal(r.verdict, FAIL); assert.match(r.why, /caller ci .* needs exit 0 .* exited 3/);
});

test("AA20 fails when an admission caller admits the content-only run", async () => {
  const lax = (r) => { if (r.status !== 0) throw new Error("refused"); };
  const r = await judgeCallers(defs, "/repo", { run: gate({ "check --full-a": full, check: partial0 }), verdictOf: async () => lax, listProblems: [] });
  assert.equal(r.verdict, FAIL); assert.match(r.why, /admitted the content-only run/);
});

test("AA20 fails when an admission caller refuses the full run of a clean commit", async () => {
  const r = await judgeCallers(defs, "/repo", { run: gate({ "check --full-a": { status: 0, stdout: "class A content pass" }, check: partial0 }), verdictOf: async () => gateVerdict, listProblems: [] });
  assert.equal(r.verdict, FAIL); assert.match(r.why, /refused the full gate run/);
});

test("AA20 discovery: a file naming the gate that is in neither list fails; a caller whose call changed fails", () => {
  assert.deepEqual(list(), []);
  assert.match(list({ extra: { "new-workflow.yml": 1 } }).join(), /new-workflow\.yml names rightkit-gate and is in neither callers nor namesOnly/);
  assert.match(list({ files: { ...files, "ci.yml": "run: rightkit-gate --to compile" } }).join(), /caller ci: ci\.yml no longer contains its recorded call/);
  assert.match(list({ files: { "admit.mjs": files["admit.mjs"] } }).join(), /caller ci: ci\.yml is gone/);
});

test("APP_CALLERS lists every file of RightKit that names the gate, and each caller's call is still there", () => {
  const here = path.dirname(fileURLToPath(import.meta.url));
  assert.deepEqual(callerListProblems(APP_CALLERS, path.resolve(here, "..", "..")), []);
});

// What the door accepts (go-door.mjs parseDoorArgs and runGoDoor): --to preflight|compile|ci|ci-only and the check alias, --repo, --commit, --workspace, and --rule-tier
// compile with --to preflight only. A caller that sends anything else is exit 2 with nothing started.
const doorArgv = (args) => (args[0] === "check" ? ["--to", "check", ...args.slice(1)] : args);
const doorProblem = (argv) => {
  const parsed = parseDoorArgs(argv);
  if (parsed.problem) return parsed.problem;
  const stage = wantsGoGate(argv);
  if (!stage) return `--to ${parsed.to} is not a door stage`;
  if ((stage === "ci" || stage === "ci-only") && parsed.workspaces.length) return `--to ${parsed.to} cannot target a workspace`;
  if (parsed["rule-tier"] !== undefined && (stage !== "preflight" || parsed["rule-tier"] !== "compile")) return `--rule-tier ${parsed["rule-tier"]} is refused with --to ${parsed.to}`;
  return null;
};

test("every recorded caller's arguments, and the admission command it records, are accepted by the door", () => {
  const sha = "9da554ea136a70b7a82fb466ca7e00e0fd85ce37";
  for (const c of APP_CALLERS.callers) {
    assert.equal(doorProblem(doorArgv(c.args.map((a) => a.replaceAll("{sha}", sha)))), null, `${c.id}: ${c.args.join(" ")}`);
    if (c.refuseArgs) assert.equal(doorProblem(doorArgv(c.refuseArgs.map((a) => a.replaceAll("{sha}", sha)))), null, `${c.id} refuseArgs`);
  }
  const admission = APP_CALLERS.callers.find((c) => c.kind === "admission");
  const recorded = admission.marker.replace("${sha}", sha).replace(/^rightkit-gate /, "").split(" ");
  assert.equal(doorProblem(recorded), null, admission.marker);
  assert.deepEqual(recorded, ["--to", "check", "--commit", sha]);
});

test("the door refuses what the old callers sent: --full-a, --scope, --rule-tier release, --to release, --unit", () => {
  for (const argv of [["--to", "check", "--full-a"], ["--to", "check", "--scope", "x"], ["--to", "check", "--rule-tier", "release"], ["--to", "release", "--unit", "cargo:x"]]) {
    assert.notEqual(doorProblem(argv), null, argv.join(" "));
  }
});

test("AA20 an admission caller with no content-only run to refuse is judged on the run it has", async () => {
  const one = { callers: [{ id: "admit", file: "admit.mjs", kind: "admission", marker: "x", verdictExport: "gateVerdict", args: ["check"], repo: "rightkit" }], namesOnly: {} };
  const r = await judgeCallers(one, "/repo", { run: gate({ check: full }), verdictOf: async () => gateVerdict, listProblems: [] });
  assert.equal(r.verdict, PASS, r.why);
});

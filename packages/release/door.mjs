import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { readGateStored, GATE_STORED_STAGES } from "./gate-release-admission.mjs";
import { readSourceSplit, SourceSplitError } from "./source-split.mjs";

// The door check of a release command (bogusyogi/orthic#36 RK-03): the command runs only when the managed, pinned gate's `gate stored` answers
// for the exact current commit (HEAD of a clean tracked tree) at a stage at least as strong as `stage`. The run record RK_GATE_RUN is gone; nothing
// in the environment admits a command. `readStored` is the injection point for a stand-in gate (never RK_GATE); `managedGate`, `spawn` and
// `readFile` pass through to the reader. Returns a sentence naming what to run, or null.
export function doorRefusal({ cwd = process.cwd(), env = process.env, command = "this build step", stage = "preflight", run = spawnSync, readStored = readGateStored, ...gate } = {}) {
  if (stage === "check") stage = "preflight";
  const next = stage === "package" ? "have `right-release` run the gate's package stage for this commit first (the door has no `--to package`)" : `run \`rightkit-gate --to ${stage}\` for this commit first`;
  if (!GATE_STORED_STAGES.includes(stage)) return `${command}: unknown door stage ${JSON.stringify(stage)} (one of ${GATE_STORED_STAGES.join(", ")})`;
  const git = (args) => { const r = run("git", args, { cwd, encoding: "utf8", windowsHide: true }); return r.status === 0 ? String(r.stdout ?? "").trim() : null; };
  const top = git(["rev-parse", "--show-toplevel"]);
  const commit = top ? git(["rev-parse", "HEAD"]) : null;
  if (!top || !/^[0-9a-f]{40}$/.test(commit ?? "")) return `${command} runs only in a git checkout with a commit, once the gate has stored that commit at stage ${stage}: ${next}`;
  const dirty = git(["status", "--porcelain", "--untracked-files=no"]);
  if (dirty === null || dirty !== "") return `${command} admits only a clean tracked tree at the exact stored commit; this checkout has uncommitted changes to tracked files: commit them, then ${next}`;
  // Inside a gate step the checkout is the gate's snapshot, whose own .git gives it another store key: ask about the real checkout.
  let split = null;
  try { split = readSourceSplit({ env, cwd, run }); } catch (error) {
    if (!(error instanceof SourceSplitError)) throw error;
    return `${command} runs in a gate snapshot whose source checkout cannot be resolved (${error.message}): ${next}`;
  }
  if (split && split.commit !== commit) return `${command} runs in a gate snapshot at ${commit}, but the gate step is for ${split.commit}: ${next}`;
  // RustRight echoes the requested stored stage even when no output has been produced.
  // A preflight verdict by itself cannot admit a compile or package consumer.
  const stored = readStored({ ...gate, commit, to: stage, requireOutputs: stage !== "preflight", repo: split ? split.checkout : path.resolve(top), env });
  if (stored.ok === true) return null;
  return `${command} needs the gate to have stored commit ${commit} at stage ${stage} or stronger (${(stored.problems ?? ["no answer"]).slice(0, 3).join("; ")}): ${next}`;
}

export function requireDoor(command, options = {}) {
  const refusal = doorRefusal({ ...options, command });
  if (!refusal) return;
  process.stderr.write(`${refusal}\n`);
  process.exit(2);
}

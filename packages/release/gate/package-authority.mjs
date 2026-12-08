// R2.2 step 5: `right-release build` inside the RustRight gate's package step.
//
// The gate runs a package step only after the commit's Class A passed, in its own copy of the commit, which has no git
// history; the app check that guards `right-release build` elsewhere cannot run there and is not needed. The command
// does not take the environment's word for it: it asks the gate (`gate authorize --operation compile`), which says yes
// only to a process inside the running step's own process tree, and names the job, commit and stage it is bound to
// (RustRight RR-3). Only a live package-stage lease for the very commit in GATE_COMMIT stands in for the app check.
import { spawnSync } from "node:child_process";
import { locateGate } from "./go-door.mjs";

export function gatePackageAuthority({ env = process.env, spawn = spawnSync, locate = locateGate } = {}) {
  if (!env.GATE_LEASE || !env.GATE_COMMIT) return { allowed: false, why: "not inside a gate step" };
  const gate = locate({ env });
  if (!gate) return { allowed: false, why: "the gate that started this step is not found (RK_GATE or PATH)" };
  const r = spawn(gate, ["authorize", "--operation", "compile"], { env, encoding: "utf8", windowsHide: true });
  if (r.error) return { allowed: false, why: `gate authorize could not start (${r.error.code ?? r.error.message})` };
  let answer = null;
  try { answer = JSON.parse(String(r.stdout ?? "").trim()); } catch { answer = null; }
  if (r.status !== 0 || answer?.allowed !== true) return { allowed: false, why: `the gate refused: ${answer?.reason ?? `exit ${r.status}`}` };
  if (answer.stage !== "package") return { allowed: false, why: `the gate's lease is for the ${answer.stage ?? "unknown"} stage, not package` };
  if (answer.commit !== env.GATE_COMMIT) return { allowed: false, why: "the gate's lease names another commit" };
  return { allowed: true, job: answer.job, workspace: answer.workspace, commit: answer.commit };
}

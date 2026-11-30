import { spawnSync } from "./background-process.mjs";
import { requireDoorRun } from "./gate-stages.mjs";
import { doorContextFor } from "./source-split.mjs";

export function doorRefusal({ cwd = process.cwd(), env = process.env, command = "this build step", run = spawnSync, alive } = {}) {
  let context;
  try { context = doorContextFor({ cwd, env, run }); } catch (error) { return `${command}: ${error.code ?? "RK_SOURCE_SPLIT"}: ${error.message}`; }
  if (!context) return `${command} runs only in a git checkout, through the one door: rightkit-gate --to <stage>`;
  return requireDoorRun({ env, commonDir: context.commonDir, commit: context.commit, command, ...(alive ? { alive } : {}) });
}

export function requireDoor(command, options = {}) {
  const refusal = doorRefusal({ ...options, command });
  if (!refusal) return;
  process.stderr.write(`${refusal}\n`);
  process.exit(2);
}

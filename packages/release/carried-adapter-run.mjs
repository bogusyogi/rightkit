#!/usr/bin/env node
import { carriedCargoMapOf, runStageAdapter } from "./stage-seam.mjs";

const [first, ...rest] = process.argv.slice(2);
if (first === "--skip-install") {
  process.stderr.write(`rightkit-gate: snapshot route: skipped \`pnpm ${rest.join(" ")}\`: the gate already installed this snapshot's dependencies (a stage never installs into the commit's snapshot)\n`);
  process.exit(0);
}
const separator = rest.indexOf("--");
const adapter = first;
const args = separator >= 0 ? rest.slice(separator + 1) : [];
const carried = carriedCargoMapOf(process.env);
if (!adapter || separator !== 0 || !carried?.map) {
  process.stderr.write(`rightkit-gate: RK_ADAPTER_CARRIER_MISSING: ${!adapter || separator !== 0 ? "usage: carried-adapter-run.mjs <adapter> -- <args>" : (carried?.error ?? "no carried map in the environment")}; a snapshot stage's step is never sent to the client around its carrier\n`);
  process.exit(101);
}
const result = runStageAdapter(adapter, args, { cwd: process.cwd(), env: process.env, stdio: "inherit" }, { map: carried.map });
if (result.error) process.stderr.write(`rightkit-gate: ${result.error.message}\n`);
process.exit(result.status ?? 1);

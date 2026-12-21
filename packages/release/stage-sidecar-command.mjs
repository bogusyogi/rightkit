#!/usr/bin/env node
import { invokedDirectly } from "./invoked-directly.mjs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { defaultReleaseConfigFile, importReleaseConfig } from "./release-config.mjs";
import { planSidecarStaging, resolveTargetTriple, stageSidecars } from "./stage-sidecar.mjs";
import { readSourceSplit } from "./source-split.mjs";
import { nodeHostTriple } from "./node-host-triple.mjs";

export function parseStageSidecarArgs(argv, cwd = process.cwd()) {
  const opts = { config: defaultReleaseConfigFile(cwd), target: undefined, json: false, check: false, ifStale: false, prebuildOnly: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--config" || arg === "--target") {
      const value = argv[i + 1];
      if (!value || value.startsWith("--")) throw new Error(`${arg} needs a value`);
      opts[arg.slice(2)] = value;
      i += 1;
    } else if (arg === "--json") opts.json = true;
    else if (arg === "--check") opts.check = true;
    else if (arg === "--if-stale") opts.ifStale = true;
    else if (arg === "--prebuild-only") opts.prebuildOnly = true;
    else throw new Error(`unknown stage-sidecar argument: ${arg}`);
  }
  return opts;
}

export { nodeHostTriple };

export function formatSidecarPlan(plan) {
  const lines = [`right-release stage-sidecar --check: target ${plan.target}, mode ${plan.mode}, stageDir ${plan.stageDir}${plan.wipeStageDir ? " (wipeStageDir)" : ""}`];
  for (const entry of plan.entries) {
    if (entry.skipped) lines.push(`  [${entry.index}] ${entry.kind}: skipped (platforms ${entry.platforms.join(",")})`);
    else lines.push(`  [${entry.index}] ${entry.kind}: ${entry.outputs.join(", ")}${entry.externalBin ? " (externalBin)" : ""}${entry.clean ? " (clean)" : ""}${entry.url ? ` <- ${entry.url}` : ""}`);
  }
  if (plan.nestedBrokerRisk) lines.push("  warning: running inside an outer broker build; staging would fail with STAGE_SIDECAR_NESTED_BROKER (run stage-sidecar in recipe prepare, before the Tauri build)");
  lines.push("right-release stage-sidecar --check: manifest is valid; nothing was staged");
  return lines;
}

async function main() {
  const opts = parseStageSidecarArgs(process.argv.slice(2));
  const configPath = path.resolve(opts.config);
  const appRoot = path.dirname(configPath);
  const split = readSourceSplit({ cwd: appRoot });
  const config = await importReleaseConfig(configPath, { lenient: true });
  if (config?.sidecars === undefined) throw new Error(`${opts.config} declares no sidecars`);
  if (opts.check) {
    const target = (opts.target === "package" ? undefined : opts.target) ?? process.env.TAURI_ENV_TARGET_TRIPLE ?? nodeHostTriple();
    const plan = planSidecarStaging({ manifest: config.sidecars, target });
    if (opts.json) console.log(JSON.stringify(plan, null, 2));
    else for (const line of formatSidecarPlan(plan)) console.log(line);
    return;
  }
  let wanted = opts.target;
  if (wanted === "package") {
    const { macPackageStagesSidecars, macPackageTriple } = await import("./package-recipe-targets.mjs");
    const mac = process.platform === "darwin" ? config?.targets?.mac?.macPackage : undefined;
    wanted = mac && macPackageStagesSidecars(mac) ? macPackageTriple(mac) : undefined;
  }
  const target = resolveTargetTriple({ target: wanted, cwd: appRoot });
  const result = await stageSidecars({ appRoot, manifest: config.sidecars, target, ifStale: opts.ifStale, prebuildOnly: opts.prebuildOnly, ...(split ? { cacheRoot: split.checkoutAppRoot } : {}), deps: { warn: (line) => console.error(line) } });
  if (result.prebuildOnly) {
    console.log(opts.json ? JSON.stringify(result, null, 2) : `right-release stage-sidecar --prebuild-only: ${result.submitted} cargo-bin build(s) submitted, ${result.failed} failed; nothing was staged`);
    if (result.failed > 0) process.exitCode = 1;
    return;
  }
  if (opts.json) console.log(JSON.stringify(result, null, 2));
  else {
    for (const file of result.files ?? []) console.log(`right-release stage-sidecar: staged ${typeof file === "string" ? file : file.path ?? JSON.stringify(file)}`);
    console.log(`right-release stage-sidecar: externalBin ${JSON.stringify(result.externalBinNames ?? [])}; receipt ${result.receiptPath}`);
  }
}

if (invokedDirectly(import.meta.url)) {
  main().catch((error) => {
    console.error(`right-release stage-sidecar: ${error.code ? `[${error.code}] ` : ""}${error.message}`);
    const tail = String(error.details?.stderr ?? "").trim().split(/\r?\n/).slice(-8).join("\n");
    if (tail) console.error(`right-release stage-sidecar: its stderr ended:\n${tail}`);
    process.exitCode = 1;
  });
}

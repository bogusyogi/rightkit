#!/usr/bin/env node
// CLI entry for `right-release sync [--plan | --check] [--repo <dir>] [--sync-doors] [--json]`.
import path from "node:path";
import { fileURLToPath } from "node:url";
import { applyRepoSync, planRepoSync } from "./app-sync.mjs";

// gate.json is retired (the Go gate reads .gate.toml), so the two flags that steered its generation are refused.
const RETIRED_FLAGS = ["--no-gate-json", "--include-standard-floor"];

export function runSyncCli(argv = process.argv.slice(2), { out = console.log, err = console.error, cwd = process.cwd() } = {}) {
  const value = (flag) => {
    const eq = argv.find((a) => a.startsWith(`${flag}=`));
    if (eq) return eq.slice(flag.length + 1);
    const i = argv.indexOf(flag);
    return i >= 0 ? argv[i + 1] : undefined;
  };
  if (argv.includes("-h") || argv.includes("--help")) {
    out("Usage: right-release sync [--plan | --check] [--repo <dir>] [--sync-doors] [--json]");
    return 0;
  }
  for (const flag of RETIRED_FLAGS) {
    if (argv.some((a) => a === flag || a.startsWith(`${flag}=`))) {
      err(`right-release sync: ${flag} is retired: gate.json is retired (the Go gate reads .gate.toml), so sync neither writes it nor takes this flag`);
      return 2;
    }
  }
  const mode = argv.includes("--check") ? "check" : argv.includes("--plan") ? "plan" : "sync";
  const repo = path.resolve(value("--repo") ?? cwd);
  const asJson = argv.includes("--json");
  const plan = planRepoSync(repo, { syncDoors: argv.includes("--sync-doors") });

  if (mode === "sync") {
    const written = applyRepoSync(plan);
    if (asJson) {
      out(JSON.stringify({ mode, repo: plan.info.repo, capabilities: plan.info.capabilities, written, blockers: plan.blockers }, null, 2));
    } else {
      out(`right-release sync (${plan.info.name}): wrote ${written.length} file(s)${written.length ? `: ${written.join(", ")}` : ""}`);
      for (const b of plan.blockers) err(`  blocker [${b.rule}] ${b.file ?? ""}: ${b.message}`);
    }
    return plan.blockers.length > 0 ? 1 : 0;
  }

  if (asJson) {
    out(JSON.stringify({
      mode,
      repo: plan.info.repo,
      capabilities: plan.info.capabilities,
      clean: plan.clean,
      actions: plan.actions.map(({ file, kind, reason }) => ({ file, kind, reason })),
      blockers: plan.blockers,
    }, null, 2));
  } else {
    out(`right-release sync --${mode} (${plan.info.name}) capabilities=[${plan.info.capabilities.join(", ")}]`);
    for (const a of plan.actions) out(`  [${a.kind}] ${a.file} — ${a.reason}`);
    for (const b of plan.blockers) out(`  [blocker:${b.rule}] ${b.file ?? ""}: ${b.message}`);
    if (plan.clean) out("  status: clean (matches canonical standard)");
    else out(`  status: ${plan.actions.length} managed drift item(s), ${plan.blockers.length} manual/security blocker(s)`);
  }
  return mode === "check" && !plan.clean ? 1 : 0;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exit(runSyncCli());
}

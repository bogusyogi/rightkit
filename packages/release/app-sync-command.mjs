#!/usr/bin/env node
import { invokedDirectly } from "./invoked-directly.mjs";
// CLI entry for `right-release sync [--plan | --check] [--repo <dir>] [--sync-doors | --desktop] [--json]`.
import path from "node:path";
import { fileURLToPath } from "node:url";
import { applyRepoSync, planDesktopSync, planRepoSync } from "./app-sync.mjs";

// gate.json is retired (the Go gate reads .gate.toml), so the two flags that steered its generation are refused.
const RETIRED_FLAGS = ["--no-gate-json", "--include-standard-floor"];

export function runSyncCli(argv = process.argv.slice(2), { out = console.log, err = console.error, cwd = process.cwd() } = {}) {
  if (argv.includes("-h") || argv.includes("--help")) {
    out("Usage: right-release sync [--plan | --check] [--repo <dir>] [--sync-doors | --desktop] [--json]");
    out("--desktop retires standalone gate/release scripts and pins lockfile checkout bytes. Run right-release ship --no-upload --platform mac|win directly.");
    return 0;
  }
  for (const flag of RETIRED_FLAGS) {
    if (argv.some((a) => a === flag || a.startsWith(`${flag}=`))) {
      err(`right-release sync: ${flag} is retired: gate.json is retired (the Go gate reads .gate.toml), so sync neither writes it nor takes this flag`);
      return 2;
    }
  }
  let directory;
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--repo" || arg.startsWith("--repo=")) {
      if (directory) { err("right-release sync: specify --repo once"); return 2; }
      directory = arg === "--repo" ? argv[++i] : arg.slice(7);
      if (!directory || directory.startsWith("--")) { err("right-release sync: --repo requires a directory"); return 2; }
    } else if (!["--check", "--plan", "--desktop", "--sync-doors", "--json"].includes(arg)) {
      err("right-release sync: unknown option. See right-release sync --help.");
      return 2;
    }
  }
  const mode = argv.includes("--check") ? "check" : argv.includes("--plan") ? "plan" : "sync";
  const repo = path.resolve(cwd, directory ?? ".");
  const asJson = argv.includes("--json");
  const desktop = argv.includes("--desktop");
  if (desktop && argv.includes("--sync-doors")) { err("right-release sync: choose --desktop or --sync-doors"); return 2; }
  const plan = desktop ? planDesktopSync(repo) : planRepoSync(repo, { syncDoors: argv.includes("--sync-doors") });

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

if (invokedDirectly(import.meta.url)) {
  process.exit(runSyncCli());
}

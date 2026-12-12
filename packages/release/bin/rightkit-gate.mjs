#!/usr/bin/env node
import fs from "node:fs";
import { fileURLToPath } from "node:url";
import { runGoDoor, wantsGoGate } from "../gate/go-door.mjs";
import { checkAnsweredWithoutGate } from "../gate/check-args.mjs";
import { runLegacyGateCli } from "../gate/legacy-main.mjs";
const invokedDirectly = (() => {
  try { return fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url)); } catch { return false; }
})();
// The subcommands that are not door stages and still have a live caller. Each runs in the old controller until RK-02
// removes it or moves it; nothing else reaches that controller from here (bogusyogi/orthic#36 RK-01).
const NOT_THE_DOOR = Object.freeze([
  "install-hook", // RK-02: remove or move (desktop-app-template prepare script, pipeline-admission)
  "stage", // RK-02: remove or move (publish-app.yml)
  "clippy", // RK-02: remove or move (door-policy)
  "candidate-receipt", // RK-02: remove or move
  "snapshot", // RK-02: remove or move
  "env-digest", // RK-02: remove or move
  "live-scans", // RK-02: remove or move
  "--version", // RK-02: remove or move (pipeline-admission)
  "-v", // RK-02: remove or move
  "--help", // RK-02: remove or move (rk-release-canary-leg)
  "-h", // RK-02: remove or move
]);
const USAGE = "usage: rightkit-gate --to check|compile|ci [--repo <dir>] [--commit <sha>] [--workspace <id>]... | rightkit-gate check [--list | --rule-tier compile|release] | rightkit-gate install-hook | --version | --help";
// R1-R3: every `--to` door stage goes exclusively to the RustRight Go gate (never falls back to legacy-main).
// `check` is `--to check` (orthic#36 proposal 127), except the two forms that check no commit: `check --list`
// prints the rule list and a `--rule-tier` that is not a tier is a usage error. Those are answered here, so
// they run no Class A. Anything else that is not a door stage or one of NOT_THE_DOOR is 2 with the usage, and
// nothing is started: the old controller's other routes (--class-a, --full-a, --all, --pre-push, --worktree) are closed.
if (invokedDirectly) {
  const argv = process.argv.slice(2);
  const answeredHere = argv[0] === "check" && checkAnsweredWithoutGate(argv.slice(1));
  if (argv[0] === "check" && !answeredHere) process.exit(runGoDoor(["--to", "check", ...argv.slice(1)]));
  if (argv.includes("--to") || argv.some((a) => a.startsWith("--to=")) || wantsGoGate(argv)) {
    process.exit(runGoDoor(argv));
  }
  if (answeredHere || NOT_THE_DOOR.includes(argv[0])) runLegacyGateCli();
  else {
    console.error(`rightkit-gate: ${argv.length ? JSON.stringify(argv[0]) : "no command"} is not a command of the door; nothing ran\n${USAGE}`);
    process.exit(2);
  }
}

#!/usr/bin/env node
import fs from "node:fs";
import { fileURLToPath } from "node:url";
import { runGoDoor, wantsGoGate } from "../gate/go-door.mjs";
import { checkAnsweredWithoutGate, runLegacyGateCli } from "../gate/legacy-main.mjs";
export * from "../gate/legacy-main.mjs";
const invokedDirectly = (() => {
  try { return fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url)); } catch { return false; }
})();
// R1-R3: every `--to` door stage goes exclusively to the RustRight Go gate (never falls back to legacy-main).
// `check` is `--to check` (orthic#36 proposal 127), except the two forms that check no commit: `check --list`
// prints the rule list and a `--rule-tier` that is not a tier is a usage error. Those are answered here, so
// they run no Class A. Other maintenance subcommands (e.g. `install-hook`) are answered here too.
if (invokedDirectly) {
  const argv = process.argv.slice(2);
  if (argv[0] === "check" && !checkAnsweredWithoutGate(argv.slice(1))) process.exit(runGoDoor(["--to", "check", ...argv.slice(1)]));
  if (argv.includes("--to") || argv.some((a) => a.startsWith("--to=")) || wantsGoGate(argv)) {
    process.exit(runGoDoor(argv));
  }
  runLegacyGateCli();
}

#!/usr/bin/env node
import fs from "node:fs";
import { fileURLToPath } from "node:url";
import { runGoDoor, wantsGoGate } from "../gate/go-door.mjs";
import { runLegacyGateCli } from "../gate/legacy-main.mjs";
export * from "../gate/legacy-main.mjs";
const invokedDirectly = (() => {
  try { return fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url)); } catch { return false; }
})();
// R1-R3: every `--to` door stage goes exclusively to the RustRight Go gate (never falls back to legacy-main).
// Only non-stage maintenance subcommands (e.g. `check`, `install-hook`) still dispatch cleanly.
if (invokedDirectly) {
  const argv = process.argv.slice(2);
  if (argv[0] === "check") process.exit(runGoDoor(["--to", "check", ...argv.slice(1)]));
  if (argv.includes("--to") || argv.some((a) => a.startsWith("--to=")) || wantsGoGate(argv)) {
    process.exit(runGoDoor(argv));
  }
  runLegacyGateCli();
}

#!/usr/bin/env node
import fs from "node:fs";
import { fileURLToPath } from "node:url";
import { runGoDoor, wantsGoGate } from "../gate/go-door.mjs";
import { runLegacyGateCli } from "../gate/legacy-main.mjs";
export * from "../gate/legacy-main.mjs";
const invokedDirectly = (() => {
  try { return fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url)); } catch { return false; }
})();
// R1-R3: every `--to` door stage and bare `check` go exclusively to the RustRight Go gate (never falls back to legacy-main).
// Only legacy check introspection/snapshot/plan flags and maintenance subcommands (`install-hook`) reach legacy-main.
const LEGACY_CHECK_FLAGS = new Set([
  "--list", "--rule-tier", "--only", "--full-a",
  "--snapshot", "--scope", "--plan", "--print-baseline", "--baseline", "--class-a", "--all",
]);
const isLegacyCheck = (argv) => argv[0] === "check" && argv.slice(1).some((a) => LEGACY_CHECK_FLAGS.has(a.split("=")[0]));
if (invokedDirectly) {
  const argv = process.argv.slice(2);
  if (argv[0] === "check") {
    if (argv.slice(1).some((a) => a === "--to" || a.startsWith("--to="))) {
      console.error("rightkit-gate: `check` cannot be combined with --to; use `rightkit-gate check` or `rightkit-gate --to <stage>`");
      process.exit(2);
    }
    if (!isLegacyCheck(argv)) process.exit(runGoDoor(["--to", "check", ...argv.slice(1)]));
  }
  if (argv.includes("--to") || argv.some((a) => a.startsWith("--to=")) || wantsGoGate(argv)) {
    process.exit(runGoDoor(argv));
  }
  runLegacyGateCli();
}

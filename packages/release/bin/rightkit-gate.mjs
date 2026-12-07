#!/usr/bin/env node
import fs from "node:fs";
import { fileURLToPath } from "node:url";
import { runLegacyGateCli } from "../gate/legacy-main.mjs";
import { runGoDoor, wantsGoGate } from "../gate/go-door.mjs";
export * from "../gate/legacy-main.mjs";
const invokedDirectly = (() => {
  try { return fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url)); } catch { return false; }
})();
// R2.2: a stage the RustRight gate serves goes through its door (gate/go-door.mjs SWITCHED_STAGES); every
// other command still runs the old gate until its cut step.
if (invokedDirectly) {
  if (wantsGoGate(process.argv.slice(2))) process.exit(runGoDoor(process.argv.slice(2)));
  else runLegacyGateCli();
}

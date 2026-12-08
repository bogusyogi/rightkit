#!/usr/bin/env node
import fs from "node:fs";
import { fileURLToPath } from "node:url";
import { runLegacyGateCli } from "../gate/legacy-main.mjs";
export * from "../gate/legacy-main.mjs";
const invokedDirectly = (() => {
  try { return fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url)); } catch { return false; }
})();
if (invokedDirectly) runLegacyGateCli();

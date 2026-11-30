#!/usr/bin/env node
import { runCargoSync } from "./managed-cargo.mjs";

const result = runCargoSync(process.argv.slice(2), { cwd: process.cwd(), env: process.env, stdio: "inherit", windowsHide: true });
if (result.error) process.stderr.write(`rightkit-gate: ${result.error.message}\n`);
process.exit(result.status ?? 1);

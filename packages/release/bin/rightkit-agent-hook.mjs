#!/usr/bin/env node
import fs from "node:fs";
import { claudeDoorDecision } from "../door-policy.mjs";

let input = {};
try { input = JSON.parse(fs.readFileSync(0, "utf8") || "{}"); } catch { input = {}; }
process.stdout.write(`${JSON.stringify(claudeDoorDecision(input))}\n`);

#!/usr/bin/env node
// The Linux feature rows of one crate, as the gate reads them: `test <args>` for each `featureSets` row (default: one row with no
// arguments), then `check <args>` for each `checkFeatureSets` row (default `--all-features`) unless a test row already has every feature.
//   linux-feature-rows.mjs <crate>
import fs from "node:fs";
import { defaultCheckFeatureSets, hostFeatureSets } from "../../packages/release/feature-sets.mjs";

const crate = process.argv[2];
if (!crate) throw new Error("usage: linux-feature-rows.mjs <crate>");
const config = JSON.parse(fs.readFileSync(new URL("../../ci/gate.config.json", import.meta.url), "utf8"));
const entry = config.rust?.[crate] ?? {};
const tests = hostFeatureSets(entry, "linux", "featureSets", crate) ?? [[]];
const checks = tests.some((set) => set.includes("--all-features")) ? [] : (hostFeatureSets(entry, "linux", "checkFeatureSets", crate) ?? defaultCheckFeatureSets(entry, crate));
if (tests.length + checks.length === 0) throw new Error(`${crate} has no feature row for Linux`);
for (const set of tests) console.log(["test", ...set].join(" "));
for (const set of checks) console.log(["check", ...set].join(" "));

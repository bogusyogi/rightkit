#!/usr/bin/env node
// The feature rows of one crate on one system, as the gate reads them: `test <args>` for each `featureSets` row (default: one row with no
// arguments), then `check <args>` for each `checkFeatureSets` row (default `--all-features`) unless a test row already has every feature.
//   linux-feature-rows.mjs <crate> [linux|macos|windows]   (default: linux)
import fs from "node:fs";
import { defaultCheckFeatureSets, hostFeatureSets } from "../../packages/release/feature-sets.mjs";
import { hostOf } from "./check-systems.mjs";

const LABEL = { linux: "Linux", macos: "macOS", windows: "Windows" };
const [crate, system = "linux"] = process.argv.slice(2);
if (!crate) throw new Error("usage: linux-feature-rows.mjs <crate> [linux|macos|windows]");
const host = hostOf(system);
const config = JSON.parse(fs.readFileSync(new URL("../../ci/gate.config.json", import.meta.url), "utf8"));
const entry = config.rust?.[crate] ?? {};
const tests = hostFeatureSets(entry, host, "featureSets", crate) ?? [[]];
const checks = tests.some((set) => set.includes("--all-features")) ? [] : (hostFeatureSets(entry, host, "checkFeatureSets", crate) ?? defaultCheckFeatureSets(entry, crate));
if (tests.length + checks.length === 0) throw new Error(`${crate} has no feature row for ${LABEL[system]}`);
for (const set of tests) console.log(["test", ...set].join(" "));
for (const set of checks) console.log(["check", ...set].join(" "));

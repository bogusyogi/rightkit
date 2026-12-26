#!/usr/bin/env node
// The rows of one crate on one system, as RightKit's own build runs them (gate.mjs, unit path): the clippy, check, doc, test and
// serial rows of ci/gate.config.json, then the consumer rows. run-rows.mjs runs them.
//   linux-feature-rows.mjs <crate> [linux|macos|windows]          text: `test <features>` and `check <features>` (check-pack.mjs and live-consumer.mjs read it)
//   linux-feature-rows.mjs <crate> [linux|macos|windows] --json   JSON: { crate, system, assets, rows: [{ kind, command, args, env, limitMinutes }] }
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { allFeatureSets, defaultCheckFeatureSets, hostFeatureSets } from "../../packages/release/feature-sets.mjs";
import { consumerRowInvocations, consumerRows } from "../../packages/release/local-publish.mjs";
import { hostOf } from "./check-systems.mjs";
import { gateFeatures } from "./gate-tables.mjs";
import { needsChrome } from "./provision-chrome.mjs";
import { ownsWorkspace } from "./shards.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const LABEL = { linux: "Linux", macos: "macOS", windows: "Windows" };
// gate.mjs ORT_UNITS: the crates whose real-runtime tests need the pinned ONNX Runtime (run-rows.mjs provisions it on Windows).
export const ORT_UNITS = new Set(["rightkit-onnx"]);
// Cargo fingerprints include the build profile. Keep the source and archive in this job compatible.
export const CHECK_PROFILE = Object.freeze({ CARGO_INCREMENTAL: "1", CARGO_PROFILE_DEV_DEBUG: "0", CARGO_PROFILE_TEST_DEBUG: "0" });

/** The asset rule of gate.mjs (assetEnv): a crate named in ci/asset-gated.json runs with 0 unless this job provides the thing. */
export function assetPlan(crate, system, root = ROOT) {
  const listed = JSON.parse(fs.readFileSync(path.join(root, "ci", "asset-gated.json"), "utf8")).crates ?? {};
  if (!Object.hasOwn(listed, crate)) return { requireAssets: "1" };
  const provided = needsChrome({ rust: { test: [crate] } }) || (ORT_UNITS.has(crate) && system === "windows");
  return provided ? { requireAssets: "1" } : { requireAssets: "0", reason: listed[crate] };
}

/** The rows of one crate on one system. Throws when the crate has no feature row there. */
export function rowsFor(crate, system = "linux", { root = ROOT, config = JSON.parse(fs.readFileSync(path.join(root, "ci", "gate.config.json"), "utf8")) } = {}) {
  const host = hostOf(system);
  const entry = config.rust?.[crate] ?? {};
  const tests = hostFeatureSets(entry, host, "featureSets", crate) ?? [[]];
  const checks = tests.some((set) => set.includes("--all-features")) ? [] : (hostFeatureSets(entry, host, "checkFeatureSets", crate) ?? defaultCheckFeatureSets(entry, crate));
  if (tests.length + checks.length === 0) throw new Error(`${crate} has no feature row for ${LABEL[system]}`);
  const manifest = `crates/${crate}/Cargo.toml`;
  const own = ownsWorkspace(crate, root);
  const assets = assetPlan(crate, system, root);
  const env = { ...CHECK_PROFILE, RIGHTKIT_REQUIRE_ASSETS: assets.requireAssets, RIGHTKIT_REQUIRE_DESKTOP: "1" };
  const limit = entry.timeoutMinutes ?? 25;
  // rightkit-tauri-shell's tests open real windows: GTK needs a display on Linux.
  const display = crate === "rightkit-tauri-shell" && system === "linux";
  const row = (kind, args, extra = {}) => ({ kind, command: "cargo", args, env: { ...env, ...extra }, limitMinutes: limit });
  const rows = [];
  for (const set of tests) rows.push(row("clippy", ["clippy", "--locked", "--all-targets", "--no-deps", "--manifest-path", manifest, ...set, "--", "-D", "warnings"]));
  for (const set of checks) rows.push(row("check", ["check", "--locked", "--all-targets", "--manifest-path", manifest, ...set]));
  const docSets = [...new Map([...tests, ...checks].map((set) => [JSON.stringify(set), set])).values()];
  for (const set of docSets) rows.push(row("doc", ["doc", "--locked", "--no-deps", "--manifest-path", manifest, ...set], { RUSTDOCFLAGS: "-D warnings" }));
  for (const set of tests) {
    // gate.mjs own-workspace branch: a crate that owns its workspace is tested with --release, from its own folder.
    const release = own ? ["--release"] : [];
    rows.push(testRow(row("test", ["test", "--locked", ...release, "--manifest-path", manifest, ...set, "--no-fail-fast", "--", "--show-output"]), display));
    if (entry.alsoSerial && !own) rows.push(testRow(row("serial", ["test", "--locked", "--manifest-path", manifest, ...set, "--no-fail-fast", "--", "--test-threads=1", "--show-output"]), display));
  }
  // The tests Gate runs with the features .gate.toml names: a row that already turns them all on covers them,
  // and a row ci/gate.config.json keeps to other systems is kept off this one.
  const gateFile = path.join(root, ".gate.toml");
  const named = fs.existsSync(gateFile) ? gateFeatures(fs.readFileSync(gateFile, "utf8"), crate) : [];
  const covers = (set) => set.includes("--all-features") || (!set.includes("--no-default-features") && named.every((name) => set.join(",").split(",").includes(name)));
  if (named.length > 0 && !own && !(allFeatureSets(entry, "featureSets", crate) ?? tests).some(covers)) {
    rows.push(testRow(row("test", ["test", "--locked", "--manifest-path", manifest, "--features", named.join(","), "--no-fail-fast", "--", "--show-output"]), display));
  }
  // gate.mjs consumerRowInvocations: one cargo step per target of each consumer row (local-publish.mjs is the source gate mirrors).
  for (const consumer of consumerRows(crate, entry)) {
    for (const step of consumerRowInvocations(consumer)) rows.push({ kind: "consumer", command: "cargo", args: step.args, env: { ...env }, limitMinutes: entry.timeoutMinutes ?? 30 });
  }
  return {
    crate,
    system,
    assets: assets.reason ? { requireAssets: assets.requireAssets, reason: assets.reason } : { requireAssets: assets.requireAssets },
    ortProvided: ORT_UNITS.has(crate) && system === "windows",
    sets: { tests, checks },
    rows,
  };
}

/** Test rows on Linux for rightkit-tauri-shell run under a virtual display. */
function testRow(row, display) {
  return display ? { ...row, command: "xvfb-run", args: ["-a", row.command, ...row.args] } : row;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const argv = process.argv.slice(2);
  const json = argv.includes("--json");
  const [crate, system = "linux"] = argv.filter((arg) => arg !== "--json");
  if (!crate) {
    console.error("usage: linux-feature-rows.mjs <crate> [linux|macos|windows] [--json]");
    process.exitCode = 1;
  } else {
    try {
      const plan = rowsFor(crate, system);
      if (json) {
        const printable = { ...plan };
        delete printable.sets;
        process.stdout.write(`${JSON.stringify(printable, null, 1)}\n`);
      } else {
        for (const set of plan.sets.tests) process.stdout.write(`${["test", ...set].join(" ")}\n`);
        for (const set of plan.sets.checks) process.stdout.write(`${["check", ...set].join(" ")}\n`);
      }
    } catch (error) {
      console.error(error.message);
      process.exitCode = 1;
    }
  }
}

// asset-consent decides which crates a publication may publish without their assets. ci/asset-gated.json lists the crates whose tests need
// assets the publish workflow does not provision. A publication runs such a crate without them (RIGHTKIT_REQUIRE_ASSETS=0) only when the
// request names it in allow_missing_assets; each named crate is written to the step summary. A check names nothing: its summary says
// which tests were skipped (run-rows.mjs). The plan job runs this before the proof, for a publication only.
import fs from "node:fs";
import { pathToFileURL } from "node:url";
import { systemsFor } from "./check-systems.mjs";
import { assetPlan } from "./linux-feature-rows.mjs";

const NAME = /^rightkit-[a-z0-9-]+$/;

/** The crates a request publishes, or names, from a string of names separated by spaces. */
export function namesOf(text = "") {
  return text.split(" ").filter((name) => name !== "");
}

/**
 * The verdict for one publication. refused: one line per crate that runs without its assets and is not named, per name that is not
 * a crate of the request or not asset-gated on any system it is checked on, and per malformed name. published: the named crates that
 * run without their assets, with each system and the ci/asset-gated.json text that says what is missing.
 */
export function consent({ crates, named, systemsOf = systemsFor, planOf = assetPlan }) {
  const refused = [];
  for (const name of named) if (!NAME.test(name)) refused.push(`allow_missing_assets: "${name}" is not a crate name`);
  const without = [];
  for (const crate of crates) {
    let systems;
    try {
      systems = systemsOf(crate);
    } catch (error) {
      refused.push(`${crate}: ${error.message}`);
      continue;
    }
    const runs = [];
    for (const system of systems) {
      const plan = planOf(crate, system);
      if (plan.requireAssets === "0") runs.push({ system, reason: plan.reason });
    }
    if (runs.length > 0) without.push({ crate, runs });
  }
  for (const { crate, runs } of without) {
    if (named.includes(crate)) continue;
    for (const { system, reason } of runs) {
      refused.push(`${crate} on ${system} runs without its assets (ci/asset-gated.json: ${reason}); name it in allow_missing_assets to publish it without these tests`);
    }
  }
  for (const name of named) {
    if (!crates.includes(name)) refused.push(`allow_missing_assets names ${name}, which this publication does not publish`);
    else if (!without.some((entry) => entry.crate === name)) refused.push(`allow_missing_assets names ${name}, which ci/asset-gated.json does not list as running without its assets on any system it is checked on`);
  }
  return { refused, published: without.filter((entry) => named.includes(entry.crate)) };
}

/** The step: env CRATES and ALLOW_MISSING_ASSETS (space-separated), the step summary when GITHUB_STEP_SUMMARY is set. Returns the exit code. */
export function main(env = process.env, { systemsOf, planOf, log = console } = {}) {
  const { refused, published } = consent({
    crates: namesOf(env.CRATES),
    named: namesOf(env.ALLOW_MISSING_ASSETS),
    systemsOf,
    planOf,
  });
  for (const line of refused) log.error(`::error::${line}`);
  if (refused.length > 0) return 1;
  if (published.length > 0) {
    const text = published.map(({ crate, runs }) => `${crate} (${runs.map((run) => run.system).join(", ")}: ${runs[0].reason})`).join("; ");
    const line = `published without these tests: ${text}\n`;
    if (env.GITHUB_STEP_SUMMARY) fs.appendFileSync(env.GITHUB_STEP_SUMMARY, line);
    log.log(line.trim());
  }
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exitCode = main();
}

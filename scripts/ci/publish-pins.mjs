#!/usr/bin/env node
// A unit is not published while its reviewed closure pins a sibling outside the range it declares (G02), a sibling that is
// itself waiting to be published included. Builds do not ask this; every publish route does, for each unit, before it packs:
// publish.yml through publish-admission.mjs, publish-npm-owner.yml through pack-npm.sh.
//   node scripts/ci/publish-pins.mjs <@rightkit/name> [...]
import path from "node:path";
import { realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { publishPinProblems } from "../preflight.mjs";
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
export function refusedPins(units, options = { root }) {
  return units.flatMap((unit) => publishPinProblems({ ...options, unit }));
}
if (process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
  const problems = refusedPins(process.argv.slice(2));
  for (const { problem, fix } of problems) console.error(`::error::not published: ${problem}. Fix: ${fix}`);
  process.exit(problems.length ? 1 : 0);
}

#!/usr/bin/env node
// A unit is not published while its reviewed closure pins a sibling outside the range it declares (G02), or a sibling version
// that npm does not hold. A recipe may therefore name the sibling's version in this tree before that version is out
// (recipe-pins.mjs writes it): builds do not ask this, and one commit serves every step of a round of publications. Every
// publish route asks, for each unit, before it packs: publish.yml through publish-admission.mjs, publish-npm-owner.yml
// through pack-npm.sh. An npm answer that cannot be read refuses.
//   node scripts/ci/publish-pins.mjs <@rightkit/name> [...]
import path from "node:path";
import { readFileSync, realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { publishPinProblems } from "../preflight.mjs";
import { published } from "./publish-admission.mjs";
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
export async function refusedPins(units, { fetchImpl = fetch, ...given } = {}) {
  const options = { root, ...given };
  const inventory = options.inventory ?? JSON.parse(readFileSync(path.join(options.root, "ci/consumer-recipes.json"), "utf8"));
  const problems = await Promise.all(units.map(async (unit) => {
    const pins = Object.entries(inventory.npm?.[unit]?.closure?.install ?? {}).filter(([dep]) => dep.startsWith("@rightkit/"));
    const held = await Promise.all(pins.map(([dep, pin]) => published("npm", dep, pin, fetchImpl)));
    const absent = pins.filter((_, i) => !held[i]).map(([dep, pin]) => ({
      problem: `${unit}: reviewed closure pins ${dep} ${pin}, which npm does not hold`,
      fix: `publish ${dep} ${pin} first; if that version will never be published, correct the pin (node scripts/ci/recipe-pins.mjs)`,
    }));
    return [...publishPinProblems({ ...options, inventory, unit }), ...absent];
  }));
  return problems.flat();
}
if (process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
  const problems = await refusedPins(process.argv.slice(2));
  for (const { problem, fix } of problems) console.error(`::error::not published: ${problem}. Fix: ${fix}`);
  process.exit(problems.length ? 1 : 0);
}

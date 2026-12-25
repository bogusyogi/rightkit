#!/usr/bin/env node
// Raises the sibling pins of the npm consumer recipes to the versions in this tree, for every package whose own version is not
// published yet: ci/consumer-recipes.json, the recipe's package.json and its hash. Run it after a version is raised and commit
// the result; a second agent reviews it, never Adrian (OD-45). publish-pins.mjs still refuses each publication until npm holds every pinned version.
//   node scripts/ci/recipe-pins.mjs [--check]     --check writes nothing and exits 1 when something is behind
// Left alone: a pin of a package the unit does not depend on, and the closures of @rightkit/qa and @rightkit/tauri, which name
// reviewed dependency bytes (npm-recipe-consumer.mjs closureAgeExceptions): those exist only once the sibling is published.
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { pendingPublication, workspacePackages } from "../preflight.mjs";
import { recipeDirectory } from "./npm-recipe-consumer.mjs";

export const REVIEWED_BYTES = Object.freeze(["@rightkit/qa", "@rightkit/tauri"]);

const ANY = ["dependencies", "optionalDependencies", "peerDependencies"];
/** The workspace packages `name` depends on through `fields`, directly or through others. */
export function siblingsOf(name, packages, fields = ANY) {
  const found = new Set(), queue = [name];
  while (queue.length) {
    const manifest = packages.get(queue.pop())?.manifest ?? {};
    for (const field of fields) for (const dep of Object.keys(manifest[field] ?? {})) {
      if (dep !== name && packages.has(dep) && !found.has(dep)) { found.add(dep); queue.push(dep); }
    }
  }
  return found;
}

/** Every pin behind the tree: [{ unit, dep, from, to }]. `from` is undefined for a sibling that installing the unit brings in and
 *  the closure does not name: the consumer refuses such a lock. */
export function stalePins({ inventory, packages, pending }) {
  const out = [];
  for (const unit of pending) {
    if (REVIEWED_BYTES.includes(unit)) continue;
    const siblings = siblingsOf(unit, packages);
    for (const [dep, from] of Object.entries(inventory.npm?.[unit]?.closure?.install ?? {})) {
      const to = packages.get(dep)?.manifest.version;
      if (siblings.has(dep) && to !== from) out.push({ unit, dep, from, to });
    }
    const install = inventory.npm?.[unit]?.closure?.install;
    if (install) for (const dep of siblingsOf(unit, packages, ["dependencies"])) if (!Object.hasOwn(install, dep)) out.push({ unit, dep, from: undefined, to: packages.get(dep).manifest.version });
  }
  return out;
}

/** A recipe's package.json with its pins of `deps` equal to the reviewed closure, those it lacks included. Otherwise the two must
 *  name the same packages. */
export function pinManifest(text, install, deps, name) {
  const manifest = JSON.parse(text), missing = deps.filter((dep) => !Object.hasOwn(manifest.dependencies ?? {}, dep));
  if (missing.length) {
    manifest.dependencies = { ...manifest.dependencies, ...Object.fromEntries(missing.map((dep) => [dep, install[dep]])) };
    text = `${JSON.stringify(manifest, null, 2)}\n`;
  }
  const own = manifest.dependencies ?? {};
  if (String(Object.keys(own).sort()) !== String(Object.keys(install).sort())) throw new Error(`${name}: package.json and the reviewed closure name different packages; review them by hand`);
  return deps.reduce((out, dep) => out.replace(`"${dep}": "${own[dep]}"`, `"${dep}": "${install[dep]}"`), text);
}

export function raisePins(root, { write = true } = {}) {
  const file = path.join(root, "ci/consumer-recipes.json");
  const inventory = JSON.parse(fs.readFileSync(file, "utf8"));
  const packages = workspacePackages(root), { npm: pending } = pendingPublication(root);
  const stale = stalePins({ inventory, packages, pending });
  for (const { unit, dep, from, to } of stale) {
    const { closure, importClosures = {} } = inventory.npm[unit];
    if (from === undefined) closure.install[dep] = to;
    else for (const install of [closure.install, ...Object.values(importClosures)]) if (install[dep] === from) install[dep] = to;
  }
  // The recipe's package.json follows the closure, also where the two already disagreed: publishing refuses that.
  const files = new Map();
  for (const unit of pending) {
    const entry = inventory.npm[unit];
    if (!entry?.closure || REVIEWED_BYTES.includes(unit)) continue;
    const name = `${recipeDirectory(unit)}/package.json`, before = fs.readFileSync(path.join(root, name), "utf8");
    const after = pinManifest(before, entry.closure.install, Object.keys(entry.closure.install).filter((dep) => packages.has(dep)), unit);
    if (after === before) continue;
    files.set(name, after);
    entry.files[name] = crypto.createHash("sha256").update(after).digest("hex");
  }
  if (write && (stale.length || files.size)) {
    for (const [name, text] of files) fs.writeFileSync(path.join(root, name), text);
    fs.writeFileSync(file, `${JSON.stringify(inventory, null, 2)}\n`);
  }
  return { stale, files: [...files.keys()] };
}

if (process.argv[1] && fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url))) {
  const check = process.argv.includes("--check");
  const { stale, files } = raisePins(path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../.."), { write: !check });
  for (const { unit, dep, from, to } of stale) console.log(`${unit}: ${dep} ${from ?? "(not named)"} -> ${to}`);
  console.log(`${stale.length} pin(s) ${check ? "behind the tree" : "raised"}; ${files.length} recipe package.json ${check ? "to change" : "changed"}`);
  process.exitCode = check && (stale.length || files.length) ? 1 : 0;
}

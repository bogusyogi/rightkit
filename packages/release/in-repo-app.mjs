// RightKit's own test app (`e2e-app/` in a RightKit checkout) is built from the checkout's crates by path: it is how an unpublished
// RightKit is proven end to end (build, sign, notarize, seal, installed QA) before anything is published. That is the one place a path
// source is accepted, and only for a crate the checkout itself holds at that version. A seal made this way is a test seal: it names the
// in-repo sources and no upload or publication accepts it (release-state.mjs verifySealedRelease).
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { readSourceSplit } from "./source-split.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const IN_REPO_APP_DIR = "e2e-app";
const realOf = (file) => { try { return fs.realpathSync(file); } catch { return path.resolve(file); } };

// Inside a gate step this file runs from the gate's snapshot of the commit, while some checks read the checkout the snapshot was taken
// from: both trees are the same RightKit at the same commit. Asked once per process.
let splitMemo;
function ownSplit() {
  if (splitMemo === undefined) { try { splitMemo = readSourceSplit() ?? null; } catch { splitMemo = null; } }
  return splitMemo;
}
const answers = new Map();

/**
 * The RightKit tree `root` is the test app of, or null. It is one only when this very file runs from `<tree>/packages/release` (so an
 * installed, published @rightkit/release never qualifies) and `root` is `e2e-app` of that tree, or of the checkout that tree is the
 * gate's snapshot of. The tree returned is the one `root` is in.
 */
export function inRepoCheckout(root, { here = HERE, exists = fs.existsSync, real = realOf, split } = {}) {
  const plain = here === HERE && exists === fs.existsSync && real === realOf && split === undefined;
  if (plain && answers.has(root)) return answers.get(root);
  const answer = (() => {
    if (path.basename(here) !== "release" || path.basename(path.dirname(here)) !== "packages") return null;
    const own = path.resolve(here, "..", "..");
    if (!exists(path.join(own, "scripts", "preflight.mjs")) || !exists(path.join(own, "crates"))) return null;
    const source = split === undefined ? ownSplit() : split;
    const trees = [own, ...(source && typeof source.checkout === "string" && typeof source.snapshot === "string" && real(source.snapshot) === real(own) ? [source.checkout] : [])];
    return trees.find((tree) => real(root) === real(path.join(tree, IN_REPO_APP_DIR))) ?? null;
  })();
  if (plain) answers.set(root, answer);
  return answer;
}

/** Whether `repoRoot` is the RightKit tree this very file runs from (never true for an installed, published package). */
export function isOwnTree(repoRoot, { here = HERE, exists = fs.existsSync, real = realOf } = {}) {
  if (path.basename(here) !== "release" || path.basename(path.dirname(here)) !== "packages") return false;
  const own = path.resolve(here, "..", "..");
  return exists(path.join(own, "scripts", "preflight.mjs")) && real(repoRoot) === real(own);
}

/** The crates a checkout holds, as Map(name -> version), read from `crates/<dir>/Cargo.toml`. */
export function inRepoCrateVersions(checkout, { readdir = (dir) => fs.readdirSync(dir), readFile = (file) => fs.readFileSync(file, "utf8") } = {}) {
  const found = new Map();
  for (const dir of readdir(path.join(checkout, "crates"))) {
    let text;
    try { text = readFile(path.join(checkout, "crates", dir, "Cargo.toml")); } catch { continue; }
    const head = /^\[package\]\s*$([\s\S]*?)(?=^\[|(?![\s\S]))/m.exec(text)?.[1] ?? "";
    const name = /^name\s*=\s*"([^"]+)"/m.exec(head)?.[1];
    const version = /^version\s*=\s*"([^"]+)"/m.exec(head)?.[1];
    if (name && version) found.set(name, version);
  }
  return found;
}

/**
 * For the test app: Map(name -> version) of the crates its checkout holds, with `checkout` and the checkout's own `releaseVersion` on it;
 * for every other app, null.
 */
export function inRepoSourcesFor(root, options = {}) {
  const checkout = inRepoCheckout(root, options);
  if (!checkout) return null;
  const crates = inRepoCrateVersions(checkout, options);
  crates.checkout = checkout;
  try { crates.releaseVersion = JSON.parse((options.readFile ?? ((file) => fs.readFileSync(file, "utf8")))(path.join(checkout, "packages", "release", "package.json"))).version ?? "in-repo"; } catch { crates.releaseVersion = "in-repo"; }
  return crates;
}

const under = (parent, child, real) => { const rel = path.relative(real(parent), real(child)); return rel !== "" && !rel.startsWith("..") && !path.isAbsolute(rel); };
/** Whether the test app's `link:` spec for an @rightkit package is that package in its own checkout (`<checkout>/packages/<dir>`, same name). */
export function isInRepoPackageLink(inRepo, { appRoot, name, specifier }, { real = realOf, readFile = (file) => fs.readFileSync(file, "utf8") } = {}) {
  if (!inRepo?.checkout || !/^link:/.test(String(specifier))) return false;
  const target = path.resolve(appRoot, String(specifier).slice("link:".length));
  if (!under(path.join(inRepo.checkout, "packages"), target, real)) return false;
  try { return JSON.parse(readFile(path.join(target, "package.json"))).name === name; } catch { return false; }
}
/** Whether the test app's path dependency is a crate of its own checkout (`<checkout>/crates/<dir>`, a name the checkout holds). */
export function isInRepoCratePath(inRepo, { name, cratePath }, { real = realOf } = {}) {
  return Boolean(inRepo?.checkout) && typeof cratePath === "string" && inRepo.has(name) && under(path.join(inRepo.checkout, "crates"), cratePath, real);
}

/** The in-repo sources a sealed manifest names; a non-empty list makes it a test seal. */
export const testSealSources = (manifest) => (Array.isArray(manifest?.rightkitRegistry?.snapshot?.inRepoSources) ? manifest.rightkitRegistry.snapshot.inRepoSources : []);
export const TEST_SEAL_REFUSED = "this release was sealed from in-repo RightKit sources (RightKit's own test app): it is a test seal, made to prove signing and installed QA, and is never uploaded or published";

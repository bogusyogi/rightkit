// RightKit's own test app (`e2e-app/` in a RightKit checkout) is built from the checkout's crates by path: it is how an unpublished
// RightKit is proven end to end (build, sign, notarize, seal, installed QA) before anything is published. That is the one place a path
// source is accepted, and only for a crate the checkout itself holds at that version. A seal made this way is a test seal: it names the
// in-repo sources and no upload or publication accepts it (release-state.mjs verifySealedRelease).
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const IN_REPO_APP_DIR = "e2e-app";
const realOf = (file) => { try { return fs.realpathSync(file); } catch { return path.resolve(file); } };

/**
 * The RightKit checkout `root` is the test app of, or null. It is one only when this very file runs from `<checkout>/packages/release`
 * (so an installed, published @rightkit/release never qualifies) and `root` is `<checkout>/e2e-app`.
 */
export function inRepoCheckout(root, { here = HERE, exists = fs.existsSync, real = realOf } = {}) {
  if (path.basename(here) !== "release" || path.basename(path.dirname(here)) !== "packages") return null;
  const checkout = path.resolve(here, "..", "..");
  if (!exists(path.join(checkout, "scripts", "preflight.mjs")) || !exists(path.join(checkout, "crates"))) return null;
  return real(root) === real(path.join(checkout, IN_REPO_APP_DIR)) ? checkout : null;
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

/** For the test app: Map(name -> version) of the crates its checkout holds; for every other app, null. */
export function inRepoSourcesFor(root, options = {}) {
  const checkout = inRepoCheckout(root, options);
  return checkout ? inRepoCrateVersions(checkout, options) : null;
}

/** The in-repo sources a sealed manifest names; a non-empty list makes it a test seal. */
export const testSealSources = (manifest) => (Array.isArray(manifest?.rightkitRegistry?.snapshot?.inRepoSources) ? manifest.rightkitRegistry.snapshot.inRepoSources : []);
export const TEST_SEAL_REFUSED = "this release was sealed from in-repo RightKit sources (RightKit's own test app): it is a test seal, made to prove signing and installed QA, and is never uploaded or published";

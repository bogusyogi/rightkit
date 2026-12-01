// NN-30: one loader for smol-toml. A load failure is an environment fault (the dependency is missing or broken),
// never a "malformed TOML" result, so it is thrown as TomlLoadError and parse sites rethrow it instead of
// treating it as an unparsable file or a skipped one.
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";

export class TomlLoadError extends Error {
  constructor(cause) {
    super(`smol-toml could not be loaded: ${cause?.message ?? cause}`, { cause });
    this.name = "TomlLoadError";
  }
}

let parse;
/** The smol-toml `parse` function. Throws TomlLoadError when smol-toml cannot be loaded; the failure is not cached. */
export function loadTomlParse() {
  if (parse === undefined) {
    const bases = [import.meta.url];
    try { bases.push(pathToFileURL(fs.realpathSync(fileURLToPath(import.meta.url)))); } catch {  }
    if (process.argv[1]) bases.push(pathToFileURL(path.resolve(process.argv[1])));
    const root = process.env.RK_RELEASE_PACKAGE_ROOT;
    if (root) { let real = root; try { real = fs.realpathSync(root); } catch {  } bases.push(pathToFileURL(path.join(real, "package.json"))); }
    let last = null;
    for (const base of bases) { try { parse = createRequire(base)("smol-toml").parse; break; } catch (e) { last = e; } }
    if (parse === undefined) throw new TomlLoadError(last);
  }
  return parse;
}

/** Use first in a `catch` that guards a TOML parse: a load failure propagates, a genuine parse error falls through. */
export function rethrowIfTomlLoadError(e) {
  if (e instanceof TomlLoadError) throw e;
}

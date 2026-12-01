// NN-30: one loader for smol-toml. A load failure is an environment fault (the dependency is missing or broken),
// never a "malformed TOML" result, so it is thrown as TomlLoadError and parse sites rethrow it instead of
// treating it as an unparsable file or a skipped one.
import { createRequire } from "node:module";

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
    try { parse = createRequire(import.meta.url)("smol-toml").parse; } catch (e) { throw new TomlLoadError(e); }
  }
  return parse;
}

/** Use first in a `catch` that guards a TOML parse: a load failure propagates, a genuine parse error falls through. */
export function rethrowIfTomlLoadError(e) {
  if (e instanceof TomlLoadError) throw e;
}

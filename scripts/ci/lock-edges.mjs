import { createRequire } from "node:module";

// The TOML parser is a dependency of @rightkit/release, not of the repository root. It loads on first use: preflight starts without an
// install, and only the rule that needs the parser fails then.
const parse = (text) => createRequire(new URL("../../packages/release/package.json", import.meta.url))("smol-toml").parse(text);

/** The packages a crate always needs: its non-optional normal and build dependencies, for every target, by real package name. */
export function requiredDependencies(manifestText) {
  const manifest = parse(manifestText);
  const names = new Set();
  for (const table of [manifest, ...Object.values(manifest.target ?? {})]) {
    for (const deps of [table.dependencies, table["build-dependencies"]]) {
      for (const [name, spec] of Object.entries(deps ?? {})) if (!spec.optional) names.add(spec.package ?? name);
    }
  }
  return names;
}

/** The required dependencies that a path crate's entry in a Cargo.lock does not list, as { name, missing }. Optional ones need cargo's feature resolution and are not judged. */
export function missingLockEdges(lockText, manifestOf) {
  return (parse(lockText).package ?? []).flatMap((entry) => {
    const manifest = entry.source ? null : manifestOf(entry.name);
    if (!manifest) return [];
    const listed = new Set((entry.dependencies ?? []).map((dependency) => dependency.split(" ")[0]));
    const missing = [...requiredDependencies(manifest)].filter((name) => !listed.has(name)).sort();
    return missing.length ? [{ name: entry.name, missing }] : [];
  });
}

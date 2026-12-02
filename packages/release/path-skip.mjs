import path from "node:path";

// A path-skip rule as plain data, so it can cross to a worker thread; skipFromSpec turns it back into the predicate.
// "tracked": skip what the commit does not track (and is not a parent of something tracked).
// "ignored": skip what git reports as ignored (files, and directories by prefix).
export function skipFromSpec(spec) {
  if (!spec) return null;
  if (spec.kind === "tracked") {
    const trackedSet = new Set(spec.tracked);
    const parents = new Set();
    for (const f of trackedSet) for (let i = f.indexOf("/"); i !== -1; i = f.indexOf("/", i + 1)) parents.add(f.slice(0, i));
    return (absolute) => {
      const rel = path.relative(spec.base, absolute).replaceAll("\\", "/");
      if (!rel || rel.startsWith("..")) return false;
      return !trackedSet.has(rel) && !parents.has(rel);
    };
  }
  if (spec.kind === "ignored") {
    const files = new Set(spec.files);
    const dirs = spec.dirs;
    return (absolute) => {
      const rel = path.relative(spec.root, absolute).replaceAll("\\", "/");
      if (!rel || rel.startsWith("..")) return false;
      return files.has(rel) || dirs.some((d) => rel === d.slice(0, -1) || rel.startsWith(d));
    };
  }
  throw new Error(`unknown path-skip rule ${JSON.stringify(spec.kind)}`);
}

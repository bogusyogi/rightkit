// Gate owns each Go recipe. CI selects the workspace, never reconstructs its build or test commands.
import { loadTomlParse } from "./toml-parser.mjs";

export function goOwners(text) {
  const owners = new Map();
  for (const [id, spec] of Object.entries(loadTomlParse()(text).workspace ?? {})) {
    if (spec.kind !== "go") continue;
    if (!/^[a-zA-Z0-9._-]+$/.test(id) || !spec.dir) throw new Error(`invalid Go workspace ${id}`);
    owners.set(id, spec);
  }
  return owners;
}

// A move supplies both paths. Check both manifests for a directory or extra read that no longer exists.
// Removed workspaces cannot run at HEAD. A change to their replacement's recipe selects the replacement.
export function selectGo(current, previous, paths) {
  const shared = paths.some((p) => p === "go.work" || p === "go.work.sum");
  const manifest = paths.includes(".gate.toml");
  const affected = (spec) => spec && [spec.dir, ...(spec.extra_reads ?? [])].some((dir) =>
    paths.some((p) => dir === "." || p === dir || p.startsWith(`${dir}/`)));
  return [...current.keys()].filter((name) => {
    const now = current.get(name);
    const before = previous.get(name);
    return shared || affected(now) || affected(before) || (manifest && JSON.stringify(now) !== JSON.stringify(before));
  }).sort();
}

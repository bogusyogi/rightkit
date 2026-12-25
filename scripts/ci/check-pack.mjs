#!/usr/bin/env node
// The packaging of publish-crate-owner's check_only, for a crate whose siblings are not on crates.io yet. Cargo packages them together
// and verifies each archive against the others, then each Linux feature row is checked on the crate's own archive, the unpublished
// siblings taken from the workspace. Nothing is uploaded.
//   check-pack.mjs <crate>
import { execFileSync, spawnSync } from "node:child_process";
import path from "node:path";
import { pathToFileURL } from "node:url";

/** The workspace crates a package of `name` needs: every path dependency that keeps a version requirement, however deep. */
export function siblings(metadata, name) {
  const members = new Map(metadata.packages.filter((p) => metadata.workspace_members.includes(p.id)).map((p) => [p.name, p]));
  if (!members.has(name)) throw new Error(`${name} is not a member of the root workspace`);
  const found = new Map();
  const queue = [name];
  while (queue.length) {
    const current = members.get(queue.shift());
    for (const dependency of current.dependencies) {
      // Cargo drops a path dependency without a version from the package ("*"): only a dev-dependency may have none.
      if (!dependency.path || dependency.req === "*" || dependency.name === name || found.has(dependency.name)) continue;
      const sibling = members.get(dependency.name);
      if (!sibling) throw new Error(`${current.name} needs ${dependency.name}, which is outside the root workspace`);
      found.set(sibling.name, sibling);
      queue.push(sibling.name);
    }
  }
  return [...found.values()];
}

async function onCratesIo(name, version) {
  const response = await fetch(`https://index.crates.io/ri/gh/${name}`, { headers: { "user-agent": "rightkit-ci" } });
  if (response.status === 404) return false;
  if (!response.ok) throw new Error(`the crates.io index answered HTTP ${response.status} for ${name}`);
  return (await response.text()).split("\n").filter(Boolean).some((line) => JSON.parse(line).vers === version);
}

function cargo(args) {
  console.log(`cargo ${args.join(" ")}`);
  const { status } = spawnSync("cargo", args, { stdio: "inherit" });
  if (status !== 0) process.exit(status ?? 1);
}

async function main(crate) {
  const manifest = `crates/${crate}/Cargo.toml`;
  const metadata = JSON.parse(execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1", "--manifest-path", manifest], { encoding: "utf8", maxBuffer: 1 << 27 }));
  const missing = [];
  for (const sibling of siblings(metadata, crate)) if (!(await onCratesIo(sibling.name, sibling.version))) missing.push(sibling);
  console.log(`from the workspace, not on crates.io: ${missing.map((p) => `${p.name}@${p.version}`).join(" ") || "none"}`);
  const target = metadata.target_directory;
  cargo(["package", "--locked", "--manifest-path", manifest, "--target-dir", target, "-p", crate, ...missing.flatMap((p) => ["-p", p.name])]);
  const { version } = metadata.packages.find((p) => p.name === crate);
  const extracted = path.join(target, "package", `${crate}-${version}`, "Cargo.toml");
  const patches = missing.flatMap((p) => ["--config", `patch.crates-io.${p.name}.path=${JSON.stringify(path.dirname(p.manifest_path))}`]);
  const rows = execFileSync(process.execPath, ["scripts/ci/linux-feature-rows.mjs", crate], { encoding: "utf8" }).trim().split("\n");
  for (const row of rows) {
    const [, ...set] = row.split(" ");
    cargo(["check", ...(missing.length ? [] : ["--locked"]), ...patches, "--manifest-path", extracted, ...set]);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [crate] = process.argv.slice(2);
  if (!crate) throw new Error("usage: check-pack.mjs <crate>");
  await main(crate);
}

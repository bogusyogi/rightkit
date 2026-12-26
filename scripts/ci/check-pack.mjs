#!/usr/bin/env node
// The packaging of publish-crate-owner's check_only, for a crate whose siblings crates.io does not satisfy yet. Cargo packages them together
// and verifies each archive against the others, then each Linux feature row is checked on the crate's own archive, the unpublished
// siblings taken from the workspace. Nothing is uploaded. The feature rows are those of the system named (linux, macos or windows).
//   check-pack.mjs <crate> [linux|macos|windows]   (default: linux)
import { execFileSync, spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { hostOf } from "./check-systems.mjs";
import { CHECK_PROFILE } from "./linux-feature-rows.mjs";

/** Whether `version` meets `requirement` as `cargo metadata` states it (caret or exact). Any other form asks for `own`, the
 * workspace's version. */
export function meets(version, requirement, own) {
  const [, operator, ...parts] = /^([\^=])(\d+)(?:\.(\d+))?(?:\.(\d+))?$/.exec(requirement) ?? [];
  if (!operator) return version === own;
  const wanted = parts.filter((part) => part !== undefined).map(Number);
  const have = version.split(".").map(Number);
  // Caret: nothing left of the first non-zero part may change. Exact: none of the parts given.
  const fixed = operator === "=" ? wanted.length : (wanted.findIndex((part) => part !== 0) + 1 || wanted.length);
  if (wanted.slice(0, fixed).some((part, at) => have[at] !== part)) return false;
  for (let at = fixed; at < wanted.length; at += 1) if (have[at] !== wanted[at]) return have[at] > wanted[at];
  return true;
}

/**
 * What a package of `name` takes from the workspace. `missing`: the path siblings no published version satisfies, to be packaged
 * with it. `patched`: those and everything they reach by path, which the archive check takes from the workspace too, so that no
 * crate is in it twice. `published` answers a crate's live versions.
 */
export async function fromWorkspace(metadata, name, published) {
  const members = new Map(metadata.packages.filter((p) => metadata.workspace_members.includes(p.id)).map((p) => [p.name, p]));
  if (!members.has(name)) throw new Error(`${name} is not a member of the root workspace`);
  // Cargo drops a path dependency without a version from the package ("*"): only a dev-dependency may have none.
  const paths = (crate) => members.get(crate).dependencies.filter((d) => d.path && d.req !== "*" && d.name !== name);
  const sibling = (dependency, from) => {
    const found = members.get(dependency.name);
    if (!found) throw new Error(`${from} needs ${dependency.name}, which is outside the root workspace`);
    return found;
  };
  const missing = new Map();
  const queue = [name];
  while (queue.length) {
    const current = queue.shift();
    for (const dependency of paths(current)) {
      if (missing.has(dependency.name)) continue;
      const found = sibling(dependency, current);
      if ((await published(dependency.name)).some((version) => meets(version, dependency.req, found.version))) continue;
      missing.set(found.name, found);
      queue.push(found.name);
    }
  }
  const patched = new Map(missing);
  const below = [...missing.keys()];
  while (below.length) {
    const current = below.shift();
    for (const dependency of paths(current)) {
      if (patched.has(dependency.name)) continue;
      patched.set(dependency.name, sibling(dependency, current));
      below.push(dependency.name);
    }
  }
  return { missing: [...missing.values()], patched: [...patched.values()] };
}

/** The versions of `name` on crates.io that a requirement can pick: not yanked, no pre-release. */
export async function liveVersions(name, index = "https://index.crates.io") {
  const response = await fetch(`${index}/ri/gh/${name}`, { headers: { "user-agent": "rightkit-ci" } });
  if (response.status === 404) return [];
  if (!response.ok) throw new Error(`the crates.io index answered HTTP ${response.status} for ${name}`);
  const lines = (await response.text()).split("\n").filter(Boolean).map((line) => JSON.parse(line));
  return lines.filter((line) => !line.yanked && !line.vers.includes("-")).map((line) => line.vers);
}

/**
 * What the archive's lock file pins at another version than the workspace gives, as "name@pinned". Such a crate
 * would be in the build twice, once from crates.io and once from the workspace, and their types do not match (rightkit-spend, 26 December 2026).
 */
export function pinnedElsewhere(lock, patched) {
  const own = new Map(patched.map((p) => [p.name, p.version]));
  return lock.split(/^\[\[package\]\]\s*$/m).slice(1).flatMap((block) => {
    const name = /^name = "([^"]+)"/m.exec(block)?.[1];
    const version = /^version = "([^"]+)"/m.exec(block)?.[1];
    return own.has(name) && version !== own.get(name) ? [`${name}@${version}`] : [];
  });
}

function cargo(args) {
  console.log(`cargo ${args.join(" ")}`);
  const { status } = spawnSync("cargo", args, { stdio: "inherit", env: { ...process.env, ...CHECK_PROFILE } });
  if (status !== 0) process.exit(status ?? 1);
}

async function main(crate, system) {
  const manifest = `crates/${crate}/Cargo.toml`;
  const metadata = JSON.parse(execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1", "--manifest-path", manifest], { encoding: "utf8", maxBuffer: 1 << 27 }));
  const { missing, patched } = await fromWorkspace(metadata, crate, liveVersions);
  const named = (crates) => crates.map((p) => `${p.name}@${p.version}`).join(" ") || "none";
  console.log(`no published version meets: ${named(missing)}; taken from the workspace by the archive check: ${named(patched)}`);
  const target = metadata.target_directory;
  cargo(["package", "--locked", "--manifest-path", manifest, "--target-dir", target, "-p", crate, ...missing.flatMap((p) => ["-p", p.name])]);
  const { version } = metadata.packages.find((p) => p.name === crate);
  const extracted = path.join(target, "package", `${crate}-${version}`, "Cargo.toml");
  const patches = patched.flatMap((p) => ["--config", `patch.crates-io.${p.name}.path=${JSON.stringify(path.dirname(p.manifest_path))}`]);
  // All in one step: one alone can ask for a version of another that the workspace no longer has (rightkit-llm, 26 December 2026). Cargo takes
  // the newest that fits, which is the workspace's.
  const pinned = patched.length ? pinnedElsewhere(readFileSync(path.join(path.dirname(extracted), "Cargo.lock"), "utf8"), patched) : [];
  if (pinned.length) cargo(["update", ...patches, "--manifest-path", extracted, ...pinned.flatMap((name) => ["-p", name])]);
  const rows = execFileSync(process.execPath, ["scripts/ci/linux-feature-rows.mjs", crate, system], { encoding: "utf8" }).trim().split("\n");
  // The extracted manifest is its own workspace. Keep its lock and feature rows, but let Cargo reuse
  // matching dependencies from this job instead of starting a new target under each extracted archive.
  for (const row of rows) {
    const [, ...set] = row.split(" ");
    cargo(["check", ...(patched.length ? [] : ["--locked"]), ...patches, "--manifest-path", extracted, "--target-dir", target, ...set]);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [crate, system = "linux"] = process.argv.slice(2);
  if (!crate) throw new Error("usage: check-pack.mjs <crate> [linux|macos|windows]");
  hostOf(system);
  await main(crate, system);
}

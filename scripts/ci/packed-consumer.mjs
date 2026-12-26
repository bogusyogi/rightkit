#!/usr/bin/env node
// Installs one packed npm archive into an empty folder, with its dependencies from the registry (--ignore-scripts), and imports its exports
// the way a consumer takes them. A dependency that is not live yet:
//   publish: refuses the publication ("X needs Y, which is not live").
//   check:   is taken from the workspace, packed the same way, and named.
//   packed-consumer.mjs publish <archive.tgz> <scratch folder>
//   packed-consumer.mjs check <archive.tgz> <scratch folder>
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { pathToFileURL, fileURLToPath } from "node:url";
import { npmCliCommand } from "./consume.mjs";
import { assetsOf, npmSurface, importCheckSource, installMore, judgeSurface, optionalPeers, preflightProblems, realExec, sizeOf, surfaceSummary } from "./live-consumer.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const tail = (text, n = 400) => String(text ?? "").trim().slice(-n);

/** Whether a dependency is live at a range: npm shows a version for it. E404 or no match is not live; any other failure is an error. */
export async function liveVersion(name, spec, exec, npm, cwd) {
  const result = exec(npm.command, [...npm.prefix, "view", `${name}@${spec}`, "version"], { cwd, shell: npm.shell });
  if (result.status === 0) return result.output.trim().length > 0;
  if (/E404|No match found/.test(result.output)) return false;
  throw new Error(`npm view ${name}@${spec} failed: ${tail(result.output)}`);
}

/** The workspace folder of a package named `name` under packages/, or null. */
export function workspaceFolderOf(name, root = ROOT) {
  const packages = path.join(root, "packages");
  if (!fs.existsSync(packages)) return null;
  for (const entry of fs.readdirSync(packages)) {
    const manifest = path.join(packages, entry, "package.json");
    if (!fs.existsSync(manifest)) continue;
    if (JSON.parse(fs.readFileSync(manifest, "utf8")).name === name) return path.join(packages, entry);
  }
  return null;
}

/** What npm installs with a package by itself: its dependencies and the peers it does not call optional. */
function needed(manifest) {
  const optional = optionalPeers(manifest);
  const peers = Object.entries(manifest.peerDependencies ?? {}).filter(([name]) => !(name in optional));
  return { ...Object.fromEntries(peers), ...manifest.dependencies };
}
/**
 * The whole run. deps: unpack(archive, dir), live(name, spec) -> boolean, pack(folder, outFolder) -> archive path, exec(command, args, { cwd, shell })
 * -> { status, output }, npm ({ command, prefix, shell }), root (the checkout), log(line). Returns the summary line; throws the refusal or the failure.
 */
export async function consumePacked({ mode, archive, scratch, deps }) {
  if (mode !== "publish" && mode !== "check") throw new Error(`unknown mode "${mode}": use publish or check`);
  const consumer = path.join(scratch, "consumer");
  if (fs.existsSync(consumer)) throw new Error(`the scratch folder ${scratch} already has a consumer folder`);
  const unpacked = path.join(scratch, "unpacked");
  deps.unpack(archive, unpacked);
  const manifest = JSON.parse(fs.readFileSync(path.join(unpacked, "package", "package.json"), "utf8"));

  // Everything npm installs with the package must be live at its range. In a check, what is not live is packed from the workspace, and
  // so is what that needs in turn, each once.
  const neighbours = [];
  const companions = optionalPeers(manifest); // installed after the package itself, which must install without them
  const wanted = Object.entries({ ...companions, ...needed(manifest) }).map(([name, spec]) => ({ name, spec, by: manifest.name }));
  const taken = new Set([manifest.name]);
  for (const { name, spec, by } of wanted) {
    if (taken.has(name) || await deps.live(name, spec)) continue;
    taken.add(name);
    delete companions[name];
    const folder = mode === "check" ? deps.workspaceFolderOf(name) : null;
    if (!folder) {
      const where = mode === "check" ? " and is not in the workspace" : "";
      throw new Error(`${by} needs ${name}, which is not live${where} (it asks for ${spec})`);
    }
    const packed = deps.pack(folder, path.join(scratch, `neighbour-${neighbours.length}`));
    const opened = path.join(scratch, `opened-${neighbours.length}`);
    deps.unpack(packed, opened);
    const its = needed(JSON.parse(fs.readFileSync(path.join(opened, "package", "package.json"), "utf8")));
    for (const [next, range] of Object.entries(its)) wanted.push({ name: next, spec: range, by: name }); // the loop goes on over what is added
    neighbours.push({ name, archive: packed });
    deps.log(`${name} is not live: taken from the workspace (${path.relative(deps.root, folder).split(path.sep).join("/")}), packed the same way and installed with ${manifest.name}`);
  }
  fs.mkdirSync(consumer, { recursive: true });
  fs.writeFileSync(path.join(consumer, "package.json"), JSON.stringify({ name: "packed-consumer", version: "0.0.0", private: true }));
  const install = deps.exec(deps.npm.command, [...deps.npm.prefix, "install", "--ignore-scripts", "--no-audit", "--no-fund", path.resolve(archive), ...neighbours.map((n) => path.resolve(n.archive))], { cwd: consumer, shell: deps.npm.shell });
  if (install.status !== 0) throw new Error(`npm install of the packed archive failed: ${tail(install.output)}`);

  const more = await installMore(deps, consumer, companions);
  if (more.status !== 0) throw new Error(`npm install of the optional companions (${Object.keys(companions).join(", ")}) failed: ${tail(more.output)}`);
  const dir = path.join(consumer, "node_modules", ...manifest.name.split("/"));
  const installedPath = path.join(dir, "package.json");
  if (!fs.existsSync(installedPath)) throw new Error(`${manifest.name} is not in the installed folder`);
  const installed = JSON.parse(fs.readFileSync(installedPath, "utf8"));
  if (installed.version !== manifest.version) throw new Error(`installed ${installed.version}, not the packed ${manifest.version}`);
  const surface = npmSurface(installed, (rel) => sizeOf(path.join(dir, rel)));
  const early = preflightProblems(surface);
  if (early.length) throw new Error(early.join("; "));

  const file = path.join(consumer, "check.mjs");
  fs.writeFileSync(file, importCheckSource(surface.imports));
  const run = deps.exec(process.execPath, [file], { cwd: consumer, shell: false });
  const programRuns = surface.programs.map((program) => {
    const check = deps.exec(process.execPath, ["--check", path.join(dir, program)], { cwd: consumer, shell: false });
    return { file: program, status: check.status, output: check.output };
  });
  const problems = judgeSurface(surface, run.output, programRuns);
  if (problems.length) throw new Error(problems.join("; "));
  return `${manifest.name}@${manifest.version}: ${surfaceSummary(surface, assetsOf(run.output))}, from the installed archive`;
}

/**
 * The tar arguments that unpack an archive into a folder: tar runs in the archive's folder and is given the file's name and the folder
 * relative to it, both with forward slashes. A drive letter is what GNU tar reads as a machine name, so a folder on another drive is refused.
 */
export function unpackArgs(archive, dir, pathModule = path) {
  const from = pathModule.dirname(pathModule.resolve(archive));
  const rel = pathModule.relative(from, pathModule.resolve(dir));
  if (pathModule.isAbsolute(rel)) throw new Error(`could not unpack ${archive}: the folder ${dir} is not on the archive's drive`);
  return { cwd: from, name: pathModule.basename(archive), to: rel === "" ? "." : rel.split(pathModule.sep).join("/") };
}

/**
 * The arguments of pack-npm.sh for a folder of the checkout and an output folder: both with forward slashes, which bash and Node's
 * require take on Windows as on Unix; the folder relative to the checkout. A folder on another drive is refused.
 */
export function packArgs(folder, out, root = ROOT, pathModule = path) {
  const rel = pathModule.relative(root, folder);
  if (pathModule.isAbsolute(rel)) throw new Error(`could not pack ${folder}: it is not on the checkout's drive`);
  return { folder: rel.split(pathModule.sep).join("/"), out: out.split(pathModule.sep).join("/") };
}

export function defaultUnpack(archive, dir) {
  fs.mkdirSync(dir, { recursive: true });
  const args = unpackArgs(archive, dir);
  const result = spawnSync("tar", ["-xzf", args.name, "-C", args.to], { cwd: args.cwd, encoding: "utf8" });
  if (result.status !== 0) throw new Error(`could not unpack ${archive}: ${tail(result.stderr)}`);
}

export function defaultPack(folder, out, exec = realExec) {
  // A neighbour is packed for a check only: what it pins in turn may not be published yet either.
  const args = packArgs(folder, out);
  const result = exec("bash", ["scripts/ci/pack-npm.sh", args.folder, args.out], { cwd: ROOT, env: { ...process.env, PINS_CHECK: "true" } });
  if (result.status !== 0) throw new Error(`could not pack ${path.relative(ROOT, folder)}: ${tail(result.output)}`);
  return path.join(out, "package.tgz");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [mode, archive, scratch] = process.argv.slice(2);
  const npm = npmCliCommand();
  const deps = {
    unpack: defaultUnpack,
    live: (name, spec) => liveVersion(name, spec, realExec, npm, ROOT),
    workspaceFolderOf: (name) => workspaceFolderOf(name, ROOT),
    pack: defaultPack,
    exec: realExec,
    npm,
    root: ROOT,
    log: (line) => console.log(line),
  };
  consumePacked({ mode, archive, scratch, deps }).then(
    (summary) => console.log(summary),
    (error) => {
      console.error(`::error::${error.message}`);
      process.exitCode = 1;
    },
  );
}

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
import { npmSurface, importCheckSource, realExec } from "./live-consumer.mjs";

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

  // Each dependency must be live at its range; in check mode a dependency that is not live is packed from the workspace, and named.
  const neighbours = [];
  for (const [name, spec] of Object.entries(manifest.dependencies ?? {})) {
    if (await deps.live(name, spec)) continue;
    const folder = mode === "check" ? deps.workspaceFolderOf(name) : null;
    if (!folder) {
      const where = mode === "check" ? " and is not in the workspace" : "";
      throw new Error(`${manifest.name} needs ${name}, which is not live${where} (it asks for ${spec})`);
    }
    const packed = deps.pack(folder, path.join(scratch, `neighbour-${neighbours.length}`));
    neighbours.push({ name, archive: packed });
    deps.log(`${name} is not live: taken from the workspace (${path.relative(deps.root, folder)}), packed the same way and installed with ${manifest.name}`);
  }

  fs.mkdirSync(consumer, { recursive: true });
  fs.writeFileSync(path.join(consumer, "package.json"), JSON.stringify({ name: "packed-consumer", version: "0.0.0", private: true }));
  const install = deps.exec(deps.npm.command, [...deps.npm.prefix, "install", "--ignore-scripts", "--no-audit", "--no-fund", path.resolve(archive), ...neighbours.map((n) => path.resolve(n.archive))], { cwd: consumer, shell: deps.npm.shell });
  if (install.status !== 0) throw new Error(`npm install of the packed archive failed: ${tail(install.output)}`);

  const dir = path.join(consumer, "node_modules", ...manifest.name.split("/"));
  const installedPath = path.join(dir, "package.json");
  if (!fs.existsSync(installedPath)) throw new Error(`${manifest.name} is not in the installed folder`);
  const installed = JSON.parse(fs.readFileSync(installedPath, "utf8"));
  if (installed.version !== manifest.version) throw new Error(`installed ${installed.version}, not the packed ${manifest.version}`);
  const surface = npmSurface(installed, (rel) => fs.existsSync(path.join(dir, rel)));
  if (surface.problems.length) throw new Error(surface.problems.join("; "));
  if (surface.missing.length) throw new Error(`missing file(s): ${surface.missing.join(", ")}`);

  const file = path.join(consumer, "check.mjs");
  fs.writeFileSync(file, importCheckSource(surface.imports));
  const run = deps.exec(process.execPath, [file], { cwd: consumer, shell: false });
  const lines = run.output.split("\n").filter((line) => line.startsWith("{")).map((line) => JSON.parse(line));
  if (lines.length !== surface.imports.length) throw new Error(`the import check printed ${lines.length} of ${surface.imports.length} result(s): ${tail(run.output)}`);
  const broken = lines.filter((line) => !line.ok);
  if (broken.length) throw new Error(broken.map((line) => `import of ${line.spec} failed: ${line.error}`).join("; "));
  const skipped = surface.skipped.length ? `; not imported: ${surface.skipped.join(", ")}` : "";
  return `${manifest.name}@${manifest.version}: ${lines.length} export(s) import from the installed archive${skipped}`;
}

function defaultUnpack(archive, dir) {
  fs.mkdirSync(dir, { recursive: true });
  const result = spawnSync("tar", ["-xzf", path.resolve(archive), "-C", dir], { encoding: "utf8" });
  if (result.status !== 0) throw new Error(`could not unpack ${archive}: ${tail(result.stderr)}`);
}

function defaultPack(folder, out) {
  const result = realExec("bash", ["scripts/ci/pack-npm.sh", path.relative(ROOT, folder), out], { cwd: ROOT });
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

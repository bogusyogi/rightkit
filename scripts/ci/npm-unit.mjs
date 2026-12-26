#!/usr/bin/env node
// Tests one npm package the way RightKit's own build does (gate.mjs, npmGate): the build of its workspace closure, then its `test` script.
//   npm-unit.mjs packages/<name>
// gate.mjs itself first asks for the scans of the whole repository, which are no part of a check of one package. The answer goes to
// GITHUB_OUTPUT as status=pass, fail or allowed-no-test (no `test` script: nothing to run, as in gate.mjs); the exit code is 1 for a fail.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { pnpmBuildClosureArgs } from "./select.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");

/** The two commands of one package, the second null when it has no `test` script. */
export function npmUnitCommands(dir, manifest) {
  return { build: ["pnpm", pnpmBuildClosureArgs([manifest.name])], test: manifest.scripts?.test ? ["pnpm", ["--dir", dir, "run", "test"]] : null };
}

/** The test files of a package folder (a name with .test. or .spec. in it), node_modules left out, as paths relative to the folder. */
export function testFiles(folder) {
  const found = [];
  const walk = (relative) => {
    for (const entry of fs.readdirSync(path.join(folder, relative), { withFileTypes: true })) {
      if (entry.name === "node_modules") continue;
      const name = relative ? `${relative}/${entry.name}` : entry.name;
      if (entry.isDirectory()) walk(name);
      else if (/\.(?:test|spec)\./.test(entry.name)) found.push(name);
    }
  };
  walk("");
  return found.sort();
}

/**
 * Runs them. A build that fails is a fail, and its tests are not run. A package with no `test` script but with test files is a fail too:
 * its tests would never run, so `report` names the files.
 */
export function runNpmUnit(dir, { root = ROOT, report = (text) => console.error(text), run = (command, args) => spawnSync(command, args, { cwd: root, stdio: "inherit", shell: process.platform === "win32" }).status } = {}) {
  if (!/^packages\/[a-z0-9][a-z0-9-]*$/.test(dir)) throw new Error(`the package must be packages/<name>, not ${JSON.stringify(dir)}`);
  const { build, test } = npmUnitCommands(dir, JSON.parse(fs.readFileSync(path.join(root, dir, "package.json"), "utf8")));
  if (run(...build) !== 0) return "fail";
  if (!test) {
    const files = testFiles(path.join(root, dir));
    if (files.length === 0) return "allowed-no-test";
    report(`${dir} has test files but no test script, so they would never run: ${files.map((file) => `${dir}/${file}`).join(", ")}`);
    return "fail";
  }
  return run(...test) === 0 ? "pass" : "fail";
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const status = runNpmUnit(process.argv[2] ?? "");
  console.log(`npm unit ${process.argv[2]}: ${status}`);
  if (process.env.GITHUB_OUTPUT) fs.appendFileSync(process.env.GITHUB_OUTPUT, `status=${status}\n`);
  process.exitCode = status === "fail" ? 1 : 0;
}

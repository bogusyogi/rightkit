#!/usr/bin/env node
// Empties a folder a build stages into, so nothing an earlier stage left there survives: a runtime
// manifest refuses unlisted files. It is the first `command` sidecar of an app's list, and the
// entries that follow stage every file the folder ships:
//   node node_modules/@rightkit/release/clear-staged-dir.mjs --dir <dir> --marker <file>
// Both paths are relative to the app, which is the working directory. The marker is the output a
// `command` sidecar has to produce. A path that a linked folder leads out of the app is refused.
import fs from "node:fs";
import path from "node:path";
import { relativeInside } from "./command-spec.mjs";
import { invokedDirectly } from "./invoked-directly.mjs";

// Where `target` really is: the real path of its deepest existing part, then the rest. A dangling
// link counts as existing, so `realpathSync` throws on it.
function realTarget(target) {
  let existing = target;
  while (!fs.lstatSync(existing, { throwIfNoEntry: false }) && path.dirname(existing) !== existing) existing = path.dirname(existing);
  return path.join(fs.realpathSync(existing), path.relative(existing, target));
}

export function clearStagedDir({ appRoot, dir, marker }) {
  const inApp = (value, label) => {
    const target = path.resolve(appRoot, relativeInside(value, label));
    if (path.relative(appRoot, target) === "") throw new Error(`${label} must not be the app root`);
    const real = path.relative(fs.realpathSync(appRoot), realTarget(target));
    if (real === "" || real === ".." || real.startsWith(`..${path.sep}`) || path.isAbsolute(real)) throw new Error(`${label} must stay inside the app, but a link leads it elsewhere: ${value}`);
    return target;
  };
  const staged = inApp(dir, "--dir");
  const done = inApp(marker, "--marker");
  fs.rmSync(staged, { recursive: true, force: true });
  fs.mkdirSync(staged, { recursive: true });
  fs.mkdirSync(path.dirname(done), { recursive: true });
  fs.writeFileSync(done, `${path.basename(staged)} cleared\n`);
}

export function main(argv = process.argv.slice(2), appRoot = process.cwd()) {
  const values = {};
  for (let i = 0; i < argv.length; i += 2) {
    if (!["--dir", "--marker"].includes(argv[i]) || !argv[i + 1]) throw new Error(`unknown clear-staged-dir argument: ${argv[i]}`);
    values[argv[i].slice(2)] = argv[i + 1];
  }
  clearStagedDir({ appRoot, ...values });
}

if (invokedDirectly(import.meta.url)) {
  try {
    main();
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}

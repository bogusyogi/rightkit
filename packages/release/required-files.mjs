import { createHash } from "node:crypto";
import { readFileSync, statSync } from "node:fs";
import path from "node:path";

const isFile = (file) => {
  try { return statSync(file).isFile(); } catch { return false; }
};

export function missingFiles(root, files) {
  return files.filter((file) => !isFile(path.join(root, file)));
}

export function mismatchedFiles(root, pins) {
  return pins.flatMap(({ file, sha256 }) => {
    const actual = createHash("sha256").update(readFileSync(path.join(root, file))).digest("hex");
    return sha256 && actual === sha256.toLowerCase() ? [] : [{ file, expected: sha256 ?? null, actual }];
  });
}

/** Which desktop platform a Tauri target is: the one its triple names, else the host's. */
export function tauriTargets(triple, platform = process.platform) {
  return {
    mac: triple.includes("apple-darwin") || (!triple && platform === "darwin"),
    windows: triple.includes("windows") || (!triple && platform === "win32"),
  };
}

/** Pins for files that a manifest lists by file name, as `{ name: { sha256 } }`. */
export function manifestPins(files, entries) {
  return files.map((file) => ({ file, sha256: entries[path.basename(file)]?.sha256 }));
}

/** For an app's check script: names every missing file, then `hint`, and exits 1. */
export function requireFiles(label, root, files, hint) {
  const missing = missingFiles(root, files);
  if (missing.length === 0) return;
  console.error(`${label}: missing required files:`);
  for (const rel of missing) console.error(`  - ${rel}`);
  console.error(hint);
  process.exit(1);
}

/** For an app's check script: reports the first file that differs from its pin and exits 1. */
export function requirePins(label, root, pins) {
  const [first] = mismatchedFiles(root, pins);
  if (!first) return;
  console.error(`${label}: ${first.file} hash mismatch (manifest=${first.expected ?? "missing"}, actual=${first.actual})`);
  process.exit(1);
}

const PIN_KEYS = ["manifest", "names", "files", "values"];
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const appPath = (value) => typeof value === "string" && value.trim() !== "" && !path.isAbsolute(value) && !/^[A-Za-z]:/.test(value) && !value.replaceAll("\\", "/").split("/").includes("..");
const pointer = (value) => typeof value === "string" && value.startsWith("/");
const valueAt = (document, at) => at.slice(1).split("/").reduce((node, key) => node?.[key.replaceAll("~1", "/").replaceAll("~0", "~")], document);

/**
 * The shape problems of a `requiredPins` block; empty when it can be checked. The block is
 * `{ manifest, names?: { at, files }, files?: [{ file, at }], values?: [{ at, equals }] }`: `manifest` is a JSON file
 * in the app and every `at` a JSON pointer into it.
 */
export function requiredPinsProblems(spec) {
  if (!isObject(spec)) return ["requiredPins must be { manifest, names?, files?, values? }"];
  const problems = [];
  const unknown = Object.keys(spec).filter((key) => !PIN_KEYS.includes(key));
  if (unknown.length) problems.push(`requiredPins has unknown key(s): ${unknown.join(", ")}`);
  if (!appPath(spec.manifest)) problems.push("requiredPins.manifest must be a relative path inside the app");
  const names = spec.names;
  if (names !== undefined && !(isObject(names) && pointer(names.at) && Array.isArray(names.files) && names.files.length && names.files.every(appPath))) {
    problems.push("requiredPins.names must be { at: a JSON pointer, files: app-relative files }");
  }
  if (spec.files !== undefined && !(Array.isArray(spec.files) && spec.files.every((entry) => isObject(entry) && appPath(entry.file) && pointer(entry.at)))) {
    problems.push("requiredPins.files must list { file, at }");
  }
  if (spec.values !== undefined && !(Array.isArray(spec.values) && spec.values.every((entry) => isObject(entry) && pointer(entry.at) && ["string", "number", "boolean"].includes(typeof entry.equals)))) {
    problems.push("requiredPins.values must list { at, equals }");
  }
  if (names === undefined && !spec.files?.length && !spec.values?.length) problems.push("requiredPins has nothing to check: declare names, files or values");
  return problems;
}

/**
 * The first thing in `root` that differs from what a `requiredPins` block pins, or null: a missing pinned file, a file
 * whose SHA-256 is not the manifest's (by file name under `names.at`, else at its own pointer), or a manifest value that
 * is not the one required.
 */
export function requiredPinsProblem(root, spec) {
  const document = JSON.parse(readFileSync(path.join(root, spec.manifest), "utf8"));
  const named = spec.names?.files ?? [];
  const own = spec.files ?? [];
  const missing = missingFiles(root, [...named, ...own.map((entry) => entry.file)]);
  if (missing.length) return `missing required files: ${missing.join(", ")}`;
  const pins = [
    ...(spec.names ? manifestPins(named, valueAt(document, spec.names.at) ?? {}) : []),
    ...own.map(({ file, at }) => ({ file, sha256: valueAt(document, at) })),
  ];
  const [first] = mismatchedFiles(root, pins);
  if (first) return `${first.file} hash mismatch (manifest=${first.expected ?? "missing"}, actual=${first.actual})`;
  const wrong = (spec.values ?? []).find(({ at, equals }) => valueAt(document, at) !== equals);
  return wrong ? `${spec.manifest} ${wrong.at} is ${JSON.stringify(valueAt(document, wrong.at) ?? null)}, not ${JSON.stringify(wrong.equals)}` : null;
}

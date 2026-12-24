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

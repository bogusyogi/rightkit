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

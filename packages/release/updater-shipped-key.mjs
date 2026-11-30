import fs from "node:fs";
import path from "node:path";
import { assertUpdaterSignature } from "./github-updater-release.mjs";

export function shippedUpdaterPublicKey(appRoot, { readFile = (f) => fs.readFileSync(f, "utf8"), exists = fs.existsSync } = {}) {
  for (const rel of [["src-tauri", "tauri.conf.json"], ["tauri.conf.json"]]) {
    const file = path.join(appRoot, ...rel);
    if (!exists(file)) continue;
    const key = JSON.parse(readFile(file))?.plugins?.updater?.pubkey;
    if (typeof key === "string" && key.trim()) return { key: key.trim(), file };
    return { key: null, file };
  }
  return { key: null, file: null };
}

export function assertUpdaterMatchesShippedKey({ appRoot, file, readFile = (f) => fs.readFileSync(f), readText = (f) => fs.readFileSync(f, "utf8"), exists = fs.existsSync }) {
  const shipped = shippedUpdaterPublicKey(appRoot, { readFile: readText, exists });
  if (!shipped.key) throw new Error(`the app ships no updater public key (plugins.updater.pubkey in ${shipped.file ?? "src-tauri/tauri.conf.json"}), so an updater artifact cannot be verified; nothing is shipped`);
  assertUpdaterSignature(readFile(file), readText(`${file}.sig`), shipped.key, `updater ${path.basename(file)} against the shipped key in ${shipped.file}`);
}

// Fails the build when the private dev entry point does not carry the marker that notarization, signing and upload refuse.
// Usage: node dev-entry-check.mjs <bin> <triple> <profile>, from the app's Cargo workspace.
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";
import { PRIVATE_DEV_ENTRY_MARKER } from "./qa-control-scan.mjs";

const [bin, triple, profile] = process.argv.slice(2);
const metadata = spawnSync("cargo", ["metadata", "--no-deps", "--locked", "--format-version", "1"], { encoding: "utf8", maxBuffer: 256 * 1024 * 1024, windowsHide: true });
if (metadata.status !== 0) throw new Error(`cargo metadata failed: ${metadata.error?.message ?? metadata.stderr}`);
const file = path.join(JSON.parse(metadata.stdout).target_directory, triple, profile, triple.includes("windows") ? `${bin}.exe` : bin);
if (!readFileSync(file).includes(PRIVATE_DEV_ENTRY_MARKER)) {
  console.error(`${file} does not carry ${PRIVATE_DEV_ENTRY_MARKER}; its main must print that text, or the release refusals cannot see it`);
  process.exit(1);
}
console.log(`dev entry point ready: ${file}`);

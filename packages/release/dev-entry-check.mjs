// Fails the build when the private dev entry point does not carry the marker that notarization, signing and upload refuse.
// Usage: node dev-entry-check.mjs <bin> <triple> <profile>, from the app's Cargo workspace.
import { readFileSync } from "node:fs";
import path from "node:path";
import { resolveTargetRoot } from "./cargo-target.mjs";
import { PRIVATE_DEV_ENTRY_MARKER } from "./qa-control-scan.mjs";

const [bin, triple, profile] = process.argv.slice(2);
const file = path.join(resolveTargetRoot(path.resolve("Cargo.toml")), triple, profile, triple.includes("windows") ? `${bin}.exe` : bin);
if (!readFileSync(file).includes(PRIVATE_DEV_ENTRY_MARKER)) {
  console.error(`${file} does not carry ${PRIVATE_DEV_ENTRY_MARKER}; its main must print that text, or the release refusals cannot see it`);
  process.exit(1);
}
console.log(`dev entry point ready: ${file}`);

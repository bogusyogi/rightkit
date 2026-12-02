import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";

export const PACKAGE_HOOK_SIGNED_RECEIPT_NAME = "package-hook-signed.json";

const sha256 = (file) => createHash("sha256").update(readFileSync(file)).digest("hex");

// A nativeAssembly.packageHook may sign an EXE/DLL named in its arguments in place: the files, with their digests before the hook ran.
export function packageHookBinaries(hook, base) {
  const out = [];
  for (const arg of Array.isArray(hook?.args) ? hook.args : []) {
    if (typeof arg !== "string" || !/\.(exe|dll)$/i.test(arg)) continue;
    const file = path.resolve(base, arg);
    if (out.some((entry) => entry.file === file) || !existsSync(file) || !statSync(file).isFile()) continue;
    out.push({ file, path: arg, preSignSha256: sha256(file) });
  }
  return out;
}

// Writes the receipt beside external-bin.json (the state root) only for files whose bytes the hook changed; returns its path or null.
export function writePackageHookSignedReceipt(base, binaries, { stateRoot = process.env.RIGHT_RELEASE_STATE_ROOT, log = console.log } = {}) {
  const files = binaries
    .map(({ file, path: declared, preSignSha256 }) => ({ path: declared, preSignSha256, signedSha256: sha256(file) }))
    .filter((entry) => entry.signedSha256 !== entry.preSignSha256);
  if (!files.length) return null;
  const file = path.resolve(stateRoot ?? path.join(base, ".right-release", "receipts"), PACKAGE_HOOK_SIGNED_RECEIPT_NAME);
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, `${JSON.stringify({ contract: "rightkit-external-bin-v1", files }, null, 2)}\n`);
  log(`right-release: packageHook signed-in-place receipt ${file}`);
  return file;
}

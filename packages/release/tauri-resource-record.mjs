// What a Windows installer takes from the checkout. `tauri bundle` in the sign half reads `bundle.resources` from disk, not from the
// gate's store, and the dirty check does not see git-ignored files. So the build half records each of those files with its SHA-256, and
// the sign half refuses a checkout that holds anything else.
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { expandTauriResources } from "./install-tauri-authenticode.mjs";
import { HalfRefusal } from "./sign-half.mjs";
import { compareDigests, digestsAgree } from "./unsigned-app.mjs";

const posix = (value) => String(value).replaceAll("\\", "/");

/**
 * { "<path from the app root>": sha256 } of every file the effective Windows Tauri config bundles as a resource. `target` is
 * targets.win as the release config declares it; null for a target that is not a winPackage recipe (nothing else runs `tauri bundle`
 * in the sign half).
 */
export function windowsResourceDigests({ appRoot, target }) {
  const spec = target?.winPackage;
  if (!spec) return null;
  const root = path.resolve(appRoot);
  const cwd = path.resolve(root, spec.tauriCwd ?? ".");
  const tauriDir = [path.join(cwd, "src-tauri"), cwd].find((dir) => fs.existsSync(path.join(dir, "tauri.conf.json")));
  if (!tauriDir) throw new HalfRefusal(`no tauri.conf.json under ${cwd}, so the files the installer takes from the checkout cannot be listed`);
  const configFiles = spec.tauriConfig === undefined ? [] : [path.resolve(root, spec.tauriConfig)];
  const found = {};
  for (const { abs } of expandTauriResources({ tauriDir, configFiles })) found[posix(path.relative(root, abs))] = createHash("sha256").update(fs.readFileSync(abs)).digest("hex");
  return found;
}

/**
 * Throws HalfRefusal unless the checkout's resource files (`actual`) are the ones the build half recorded in unsigned-app.json. A path
 * the store carries is left out: it is put back from the store, and checked, before anything is signed.
 */
export function assertStoredResources({ document, actual }) {
  if (!document.resources) throw new HalfRefusal("the stored app records no resource digests (an older right-release built it), so the files this checkout would bundle cannot be checked: run `gate build` for this commit again");
  const restored = document.payload.map((entry) => entry.restoreTo);
  const fromCheckout = (map) => Object.fromEntries(Object.entries(map).filter(([file]) => !restored.some((to) => file === to || file.startsWith(`${to}/`))));
  const diff = compareDigests(fromCheckout(document.resources), fromCheckout(actual));
  if (digestsAgree(diff)) return;
  const named = ["missing", "changed", "extra"].filter((kind) => diff[kind].length).map((kind) => `${kind}: ${diff[kind].join(", ")}`).join("; ");
  throw new HalfRefusal(`the bundled resources in this checkout are not the ones the build recorded (${named}), so the installer would carry other files under this commit's name: run \`gate build\` for this commit again`);
}

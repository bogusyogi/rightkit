#!/usr/bin/env node
// What makensis runs on the uninstaller it has just written: sign it, and record that it was signed. The finished installer cannot always
// be asked, because 7-Zip does not list the uninstaller of one with a Welcome or Finish page, so this record is what the release reads.
import { appendFileSync, readFileSync } from "node:fs";
import { invokedDirectly } from "./invoked-directly.mjs";
import { main as signWindows } from "./sign-windows.mjs";

export function signUninstaller(args, { sign = signWindows, env = process.env } = {}) {
  const code = sign(args);
  if (code === 0 && env.RIGHT_RELEASE_UNINSTALLER_PROOF) appendFileSync(env.RIGHT_RELEASE_UNINSTALLER_PROOF, `${args.at(-1)}\n`);
  return code;
}

/** How many uninstallers were signed under this environment's record. */
export function signedUninstallerCount(env = process.env) {
  try { return readFileSync(env.RIGHT_RELEASE_UNINSTALLER_PROOF, "utf8").split("\n").filter(Boolean).length; } catch { return 0; }
}

/** Whether this run's record proves the uninstaller of the installer it built. A record cannot be matched to several. */
export function uninstallerProof(installers, env = process.env) {
  if (installers.length > 1) return { signed: false, gap: `${installers.length} installers were built and the record of signed uninstallers cannot be matched to each` };
  return { signed: installers.length === 1 && signedUninstallerCount(env) >= 1, gap: "none was signed while it was built" };
}
if (invokedDirectly(import.meta.url)) process.exit(signUninstaller(process.argv.slice(2)));

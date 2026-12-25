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

/** Whether the record proves the release's installer holds a signed uninstaller. A record names no installer, so it proves one only. */
export function uninstallerRecordFor(installers, env = process.env) {
  if (installers.length > 1) return { signed: false, why: `the signing record does not say which of the ${installers.length} installers each uninstaller is from` };
  return { signed: installers.length === 1 && signedUninstallerCount(env) >= 1, why: "none was signed while it was built" };
}

if (invokedDirectly(import.meta.url)) process.exit(signUninstaller(process.argv.slice(2)));

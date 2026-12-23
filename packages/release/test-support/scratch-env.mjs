// A child's environment for a test that runs a real package tool or publisher: home, caches and stores under a scratch folder
// that is removed afterwards, and no credential of this shell. Not shipped: lives under test-support/.
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";

const CREDENTIAL = /TOKEN|SECRET|PASSWORD|PASSWD|API_?KEY|ACCESS_KEY|PRIVATE_KEY|_AUTH|^(?:APPLE|AWS|AZURE|CLOUDFLARE|CF|R2|RIGHTAPPS|GH|GITHUB)_/i;

/** `env` without anything that looks like a credential. */
export const withoutCredentials = (env) => Object.fromEntries(Object.entries(env).filter(([name]) => !CREDENTIAL.test(name)));

/**
 * The variables that point a child at a scratch home. Spread them last: `{ ...process.env, ...scratchHome(t) }`.
 * With a test context the folder goes when the test ends, otherwise when this process exits.
 */
export function scratchHome(t) {
  const root = mkdtempSync(path.join(os.tmpdir(), "rk-scratch-home-"));
  const remove = () => rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  if (t) t.after(remove); else process.once("exit", remove);
  const at = (...parts) => path.join(root, ...parts);
  return {
    HOME: root,
    USERPROFILE: root,
    APPDATA: at("appdata"),
    LOCALAPPDATA: at("localappdata"),
    XDG_CONFIG_HOME: at("config"),
    XDG_CACHE_HOME: at("cache"),
    XDG_DATA_HOME: at("data"),
    XDG_STATE_HOME: at("state"),
    PNPM_HOME: at("pnpm-home"),
    npm_config_userconfig: at("npmrc"),
    npm_config_cache: at("npm-cache"),
    npm_config_store_dir: at("pnpm-store"),
    pnpm_config_store_dir: at("pnpm-store"),
    // A scratch store holds no other pnpm, so a packageManager pin must not send pnpm to download one.
    npm_config_manage_package_manager_versions: "false",
    pnpm_config_manage_package_manager_versions: "false",
    pnpm_config_pm_on_fail: "ignore",
  };
}

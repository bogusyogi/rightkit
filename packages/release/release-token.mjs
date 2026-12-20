import { readFileSync } from "node:fs";
import path from "node:path";
import { refuseManagedEnvSecrets } from "./managed-host-secrets.mjs";
import { createCredentialStore } from "./protected-credentials.mjs";
import { realHostPaths } from "./managed-roots.mjs";

export function defaultWindowsReleaseTokenFile(env = process.env) {
  return path.win32.join(realHostPaths({ env, platform: "win32" }).appData, "RightKit", "rightapps-release.token");
}

export function resolveReleaseToken({ env = process.env, platform = process.platform, credentialStore } = {}) {
  refuseManagedEnvSecrets(env, ["RIGHTAPPS_RELEASE_TOKEN", "RIGHTAPPS_RELEASE_TOKEN_FILE"]);
  const direct = env.RIGHTAPPS_RELEASE_TOKEN?.trim();
  if (direct) return direct;
  if (env.RIGHTAPPS_RELEASE_TOKEN_FILE) {
    let token;
    try { token = readFileSync(path.resolve(env.RIGHTAPPS_RELEASE_TOKEN_FILE), "utf8"); } catch { /* Use one redacted diagnostic. */ }
    if (!token?.trim()) throw new Error("RightApps release token file is missing, unreadable or empty");
    return token.trim();
  }
  return (credentialStore ?? createCredentialStore({ env, platform })).read("rightapps-release-token");
}

export async function loadReleaseToken(options) {
  return resolveReleaseToken(options);
}

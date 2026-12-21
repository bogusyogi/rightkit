import { existsSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { resolveUpdaterTrust } from "./github-updater-release.mjs";
import { PublicationError } from "./publication-artifacts.mjs";

const refuse = (detail) => { throw new PublicationError("PUBLICATION_SIGNATURE_KEY_MISMATCH", detail); };

// A valid signature under another accepted suite key does not help a client
// compiled with a different public key. Compare the platform's effective key.
export function desktopUpdaterTrust({ config, target, appRoot, platform }) {
  const distribution = config.distribution;
  const configuredPublicKey = distribution?.updaterPublicKey ?? distribution?.updaterPubkey ?? target.updater?.pubkey ?? target.updater?.publicKey;
  const trust = resolveUpdaterTrust({ app: config.app, configuredPublicKey, configuredKeyId: distribution?.updaterKeyId });
  const recipe = platform === "mac" ? target.macPackage : target.winPackage;
  const root = realpathSync.native(appRoot);
  const base = ["tauri.conf.json", "src-tauri/tauri.conf.json", config.legal?.tauriConfig, config.security?.tauriConfig]
    .filter(Boolean).map((name) => path.resolve(root, name)).find((file) => existsSync(file));
  if (!base) {
    if (recipe || config.projectType === "tauri" || target.projectType === "tauri") refuse("cannot verify the updater key without the client's tauri.conf.json");
    return trust;
  }
  const platformFile = path.join(path.dirname(base), platform === "mac" ? "tauri.macos.conf.json" : "tauri.windows.conf.json");
  let clientKey;
  const files = [base];
  if (existsSync(platformFile)) files.push(platformFile);
  if (recipe?.tauriConfig) files.push(path.resolve(root, recipe.tauriConfig));
  for (const file of new Set(files)) {
    const relative = path.relative(root, realpathSync.native(file));
    if (relative === ".." || relative.startsWith(".." + path.sep) || path.isAbsolute(relative)) refuse("Tauri config resolves outside the selected app");
    const doc = JSON.parse(readFileSync(file, "utf8"));
    const { plugins } = doc;
    if (plugins === null || plugins?.updater === null) clientKey = undefined;
    if (plugins?.updater && Object.hasOwn(plugins.updater, "pubkey")) clientKey = plugins.updater.pubkey;
  }
  if (typeof clientKey !== "string" || !clientKey || clientKey !== trust.publicKey) {
    refuse("plugins.updater.pubkey in the selected Tauri config does not match the resolved signing key for " + platform);
  }
  return trust;
}

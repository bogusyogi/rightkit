import { readFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { realHostPaths } from "./managed-roots.mjs";
import { spawnSync } from "./background-process.mjs";
import { desktopSessionRun, overSsh } from "./desktop-session-run.mjs";
import { isManagedHost, refuseManagedEnvSecrets } from "./managed-host-secrets.mjs";
import { CREDENTIAL_PROVIDER_INSTALL, updaterCredentialProvider } from "./credential-provider.mjs";

export const PROTECTED_SECRET_MISSING = "PROTECTED_SECRET_MISSING";

export const PROTECTED_SECRETS = Object.freeze({
  "cloudflare-api-token": { label: "Cloudflare API token", keychain: "rightkit-cloudflare-api-token", sharedKeychain: "CLOUDFLARE_API_TOKEN", file: "cloudflare-api-token.token" },
  "rightapps-release-token": { label: "RightApps release token", keychain: "rightkit-rightapps-release-token", file: "rightapps-release.token" },
  "qa-receipt-key": { label: "RightKit QA receipt key", keychain: null, file: "qa-receipt-key.token", darwinFile: true },
  "updater-signing-key": { label: "RightKit updater signing key", keychain: "rightsuite-updater-key", providerExec: true },
});

export class ProtectedSecretMissingError extends Error {
  constructor(name, storeCommand, { blank = false } = {}) {
    const { label } = PROTECTED_SECRETS[name];
    super(storeCommand
      ? `${label} is ${blank ? "in the protected credential store but blank; store it again" : "not in the protected credential store; store it once"} with: ${storeCommand}`
      : `${label} is not in a protected credential store on this platform`);
    this.name = "ProtectedSecretMissingError";
    this.code = PROTECTED_SECRET_MISSING;
    this.secret = name;
    this.storeCommand = storeCommand ?? null;
  }
}

export function protectedSecretStoreCommand(name, platform = process.platform, { provider, env = process.env } = {}) {
  const spec = PROTECTED_SECRETS[name];
  if (!spec) throw new Error(`unknown protected secret: ${name}`);
  if (platform === "darwin" && spec.darwinFile) return null;
  if (platform === "darwin") return `security add-generic-password -a "$USER" -s ${spec.keychain} -U -w`;
  if (platform === "win32") {
    if (spec.providerExec && !provider && platform === process.platform) {
      try { provider = updaterCredentialProvider({ env, hostPlatform: platform }).file; } catch {  }
    }
    if (spec.providerExec) return `$rightkitSecure = Read-Host -AsSecureString '${spec.label}'; $rightkitPointer = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($rightkitSecure); try { [Runtime.InteropServices.Marshal]::PtrToStringBSTR($rightkitPointer) | & ${provider ? `'${String(provider).replaceAll("'", "''")}'` : "rightkit-credentials.exe"} set --namespace '${spec.keychain}' --account ([Environment]::UserName) --replace } finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($rightkitPointer) }`;
    return `powershell -NoProfile -Command "$s = Read-Host -AsSecureString '${spec.label}'; $d = Join-Path $env:APPDATA 'RightKit'; New-Item -ItemType Directory -Force -Path $d | Out-Null; [IO.File]::WriteAllText((Join-Path $d '${spec.file}'), [Runtime.InteropServices.Marshal]::PtrToStringBSTR([Runtime.InteropServices.Marshal]::SecureStringToBSTR($s)))"`;
  }
  return null;
}

function readKeychainSecret({ service, account }) {
  const result = spawnSync("security", ["find-generic-password", "-a", account, "-s", service, "-w"], {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
  });
  if (result.error || result.status !== 0) return undefined;
  return result.stdout;
}

function readProtectedFile(file) {
  try {
    return readFileSync(file, "utf8");
  } catch (error) {
    if (error.code === "ENOENT") return undefined;
    throw new Error("protected credential file is unreadable");
  }
}

export const darwinKeyFile = (env, spec) => path.join(realHostPaths({ env, platform: "darwin" }).home, "Library", "Application Support", "RightKit", spec.file);

export function createCredentialStore({
  env = process.env,
  platform = process.platform,
  readKeychain = readKeychainSecret,
  readFile = readProtectedFile,
} = {}) {
  return {
    platform,
    read(name) {
      if (!PROTECTED_SECRETS[name]) throw new Error(`unknown protected secret: ${name}`);
      const spec = PROTECTED_SECRETS[name];
      if (spec.providerExec) throw new ProtectedSecretMissingError(name, protectedSecretStoreCommand(name, platform));
      let value;
      let blank = false;
      if (platform === "darwin") {
        value = spec.darwinFile ? readFile(darwinKeyFile(env, spec)) : readKeychain({ service: spec.keychain, account: env.USER || os.userInfo().username });
        blank = typeof value === "string" && !value.trim();
        // The entry the owner's own shells load the same token from.
        if ((typeof value !== "string" || blank) && spec.sharedKeychain) value = readKeychain({ service: spec.sharedKeychain, account: env.USER || os.userInfo().username });
        // Over SSH the login keychain is locked to the session: the protected key file the same secret is kept in answers instead.
        if ((typeof value !== "string" || !value.trim()) && !spec.darwinFile && spec.file) value = readFile(darwinKeyFile(env, spec));
      } else if (platform === "win32") {
        const appData = realHostPaths({ env, platform }).appData;
        value = readFile(path.win32.join(appData, "RightKit", spec.file));
      }
      const trimmed = typeof value === "string" ? value.trim() : "";
      blank ||= typeof value === "string";
      if (!trimmed) throw new ProtectedSecretMissingError(name, protectedSecretStoreCommand(name, platform), { blank });
      return trimmed;
    },
  };
}

export function resolveEnvBackedSecret({ name, envName, env = process.env, credentialStore, required = true }) {
  if (PROTECTED_SECRETS[name]?.providerExec) throw new Error("updater signing requires the OS credential provider execution boundary");
  refuseManagedEnvSecrets(env, [envName]);
  if (!required) return undefined;
  const store = credentialStore ?? createCredentialStore({ env });
  try {
    return store.read(name);
  } catch (error) {
    if (!(error instanceof ProtectedSecretMissingError)) throw error;
    const fallback = isManagedHost(env) ? "" : String(env[envName] ?? "").trim();
    if (fallback) return fallback;
    throw error;
  }
}

export function execWithUpdaterCredential(command, args, {
  env = process.env, cwd = process.cwd(), run, hostPlatform = process.platform, dataRoot,
  provider,
  account = os.userInfo().username,
  desktopRun = desktopSessionRun, stdout = process.stdout, stderr = process.stderr,
} = {}) {
  for (const key of Object.keys(env)) {
    if (["TAURI_SIGNING_PRIVATE_KEY", "TAURI_SIGNING_PRIVATE_KEY_PASSWORD"].includes(key.toUpperCase()) && env[key]) {
      throw new Error("updater signing key/password must come from the OS credential provider");
    }
  }
  if (!(hostPlatform === "win32" ? path.win32.isAbsolute(command) : path.isAbsolute(command))) throw new Error("credential provider child must be an absolute native executable");
  provider ??= updaterCredentialProvider({ env, hostPlatform, dataRoot }).file;
  const providerArgs = ["exec", "--namespace", PROTECTED_SECRETS["updater-signing-key"].keychain,
    "--account", account, "--env", "TAURI_SIGNING_PRIVATE_KEY", "--", command, ...args];
  const childEnv = { ...env, TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "" };
  // Windows Credential Manager answers only inside a logon session (code 1312 over plain SSH): there the child runs in the desktop session and its captured output is forwarded.
  const overDesktop = !run && hostPlatform === "win32" && overSsh(env);
  if (overDesktop) {
    const captured = desktopRun(provider, providerArgs, { cwd, env: childEnv, encoding: "utf8", windowsHide: true, shell: false });
    if (captured.stdout) stdout.write(captured.stdout);
    if (captured.stderr) stderr.write(captured.stderr);
    if (captured.error?.code === "ENOENT") throw new Error(`OS credential provider unavailable: install rightkit-credentials >=0.2.2 on PATH before updater signing (a Mac or Windows host installs it with \`${CREDENTIAL_PROVIDER_INSTALL}\`)`);
    return captured;
  }
  const result = (run ?? spawnSync)(provider, providerArgs, { cwd, env: childEnv, stdio: "inherit", shell: false, windowsHide: true });
  if (result.error?.code === "ENOENT") throw new Error(`OS credential provider unavailable: install rightkit-credentials >=0.2.2 on PATH before updater signing (a Mac or Windows host installs it with \`${CREDENTIAL_PROVIDER_INSTALL}\`)`);
  return result;
}

export function resolveCloudflareApiToken({ env = process.env, credentialStore, required = true } = {}) {
  return resolveEnvBackedSecret({ name: "cloudflare-api-token", envName: "CLOUDFLARE_API_TOKEN", env, credentialStore, required });
}

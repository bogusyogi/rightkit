import { readFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { PROTECTED_SECRETS, createCredentialStore, protectedSecretStoreCommand, resolveCloudflareApiToken } from "./protected-credentials.mjs";
import { resolveReleaseToken } from "./release-token.mjs";
import { assertPublicationDestinations } from "./r2-publication-store.mjs";
import { locateManagedGate, verifyManagedGate } from "./gate/go-door.mjs";
import { checkSignerCredential, SIGNER_ENV } from "./signer-credential.mjs";
import { desktopSessionRun, overSsh } from "./desktop-session-run.mjs";
import { underGateStep } from "./gate-step-env.mjs";
import { MIN_GATE_FOR_STORED_APP, isSplitTarget } from "./sign-half.mjs";
import { brokerManagedHost } from "./cargo-contract.mjs";
import { CredentialProviderError, providerPlatformOf, updaterCredentialProvider } from "./credential-provider.mjs";
import { ManagedHostEnvSecretError, isManagedHost } from "./managed-host-secrets.mjs";
import { resolveMacosDeveloperIdIdentity } from "./macos-signing-identity.mjs";
import { detectMacSigningSession } from "./macos-signing-session.mjs";
import { requestSigningAgentSync } from "./signing-agent-client.mjs";
import { staleSigningAgentFiles } from "./signing-agent-install.mjs";
import { defaultHardeningBlocklistPath, loadHardeningBlocklist } from "./hardening-blocklist.mjs";
import { notarytoolAuthArgs } from "./notary-auth.mjs";
import { requiredBuildExecutables } from "./project-type.mjs";
import { resolveReleaseCacheMode } from "./release-cache-mode.mjs";
import { runCargoSync } from "./managed-cargo.mjs";
import { planMediaSidecar, validateMediaSidecarConfig } from "./media-sidecar.mjs";
import { cargoFfmpegCrate, loadSidecarCatalog } from "./media-sidecar-catalog.mjs";
import { releaseProgressLimits } from "./progress-control.mjs";
import { runConfiguredChecks } from "./release-checks.mjs";
import { MSIX_SIGNING_CONTRACT } from "./msix-config.mjs";

const WINDOWS_PORTABLE_SIGNING_CONTRACT = "windows-raw-exe-authenticode-before-portable-v1";
const WINDOWS_NSIS_SIGNING_CONTRACT = "windows-raw-exe-authenticode-before-nsis-v1";
const WINDOWS_PAYLOAD_SIGNING_CONTRACT = "windows-payload-authenticode-before-nsis-v1";
const UPDATER_ENV = ["TAURI_SIGNING_PRIVATE_KEY", "TAURI_SIGNING_PRIVATE_KEY_PASSWORD"];
const NOTARY_ENV = ["APPLE_API_KEY_PATH", "APPLE_API_KEY", "APPLE_API_ISSUER"];
class CheckStopped extends Error {}
const asList = (value) => (Array.isArray(value) ? value : []);
const filled = (value) => String(value ?? "").trim() !== "";
const pathFor = (hostPlatform) => (hostPlatform === "win32" ? path.win32 : path.posix);
const tail = (text, lines = 12) => String(text ?? "").trim().split(/\r?\n/).slice(-lines).join("\n");

let bundledFeed;
const feedOf = (ctx) => ctx.feed ?? (bundledFeed ??= JSON.parse(readFileSync(new URL("./rightkit-versions.json", import.meta.url), "utf8")));

export function resolveExecutable(name, ctx) {
  const join = pathFor(ctx.hostPlatform).join;
  const key = Object.keys(ctx.env).find((candidate) => candidate.toLowerCase() === "path") ?? "PATH";
  const dirs = String(ctx.env[key] ?? "").split(ctx.hostPlatform === "win32" ? ";" : ":").filter(Boolean);
  const extensions = ctx.hostPlatform === "win32" ? ["", ...String(ctx.env.PATHEXT ?? ".COM;.EXE;.BAT;.CMD").split(";").filter(Boolean)] : [""];
  for (const dir of dirs) for (const extension of extensions) {
    const candidate = join(dir, `${name}${extension}`);
    if (ctx.exists(candidate)) return candidate;
  }
  return null;
}

const PROBE_TIMEOUT_MS = 60_000;
const CAPTURE_MAX_BUFFER = 256 * 1024 * 1024;

function probe(ctx, name, args, { cwd = ctx.root, timeout = PROBE_TIMEOUT_MS, maxBuffer } = {}) {
  const file = resolveExecutable(name, ctx);
  if (!file) return { found: false };
  const shell = ctx.hostPlatform === "win32" && !/\.(?:exe|com)$/i.test(file);
  try {
    const result = ctx.spawn(shell ? `"${file}"` : file, args, { cwd, env: ctx.env, encoding: "utf8", windowsHide: true, shell, ...(timeout ? { timeout } : {}), ...(maxBuffer ? { maxBuffer } : {}) });
    return { found: true, file, status: result.status ?? null, stdout: String(result.stdout ?? ""), stderr: String(result.stderr ?? ""), error: result.error };
  } catch (error) {
    return { found: true, file, status: null, stdout: "", stderr: "", error };
  }
}
const failed = (result) => result.error || result.status !== 0;
const why = (result) => (result.error ? result.error.message : tail(result.stderr || result.stdout, 3));

function durationText(ms) {
  if (ms >= 60_000 && ms % 60_000 === 0) return ms === 60_000 ? "1 minute" : `${ms / 60_000} minutes`;
  if (ms < 1000) return `${ms} milliseconds`;
  const seconds = Math.round(ms / 1000);
  return seconds === 1 ? "1 second" : `${seconds} seconds`;
}

function stoppedByThisTool(result, limitMs) {
  const code = result.error?.code;
  if (code === "ENOBUFS") return `wrote more than ${CAPTURE_MAX_BUFFER / 1024 / 1024} MiB of output, more than this tool captures, and was stopped before it finished`;
  if (code === "ETIMEDOUT") return limitMs ? `ran past ${durationText(limitMs)}, the build's absolute limit for a release step (RIGHT_RELEASE_ABSOLUTE_MS), and was stopped` : "did not finish in the time this tool allows and was stopped";
  return null;
}
const verdict = (found, notRun) => (notRun.length === 0 ? found : found.length === 0 ? { notRun: notRun.join("\n") } : { findings: found, notRun: notRun.join("\n") });

function readJson(ctx, file) {
  try { return JSON.parse(ctx.fs.readFileSync(file, "utf8")); } catch { return null; }
}

function packageManagerPin(ctx) {
  const declared = readJson(ctx, path.join(ctx.root, "package.json"))?.packageManager;
  return typeof declared === "string" && declared ? { pin: declared, source: "package.json packageManager" } : { pin: feedOf(ctx).packageManager, source: "the RightKit feed (rightkit-versions.json)" };
}

function rustToolchainChannel(ctx) {
  const join = pathFor(ctx.hostPlatform).join;
  for (let dir = ctx.root; ; dir = path.dirname(dir)) {
    for (const name of ["rust-toolchain.toml", "rust-toolchain"]) {
      const file = join(dir, name);
      if (!ctx.exists(file)) continue;
      const text = ctx.fs.readFileSync(file, "utf8");
      const channel = name.endsWith(".toml") ? /^\s*channel\s*=\s*"([^"]+)"/m.exec(text)?.[1] : text.trim().split(/\r?\n/)[0]?.trim();
      return channel ? { channel, file } : null;
    }
    if (dir === ctx.repoRoot || path.dirname(dir) === dir) return null;
  }
}

export function sccacheRefusal(found) {
  return `shared cache mode requires sccache >= 0.15.0${found ? ` (found ${found})` : ""}. Install with: cargo install sccache --locked; then verify: sccache --version`;
}

const UPDATER_KEYCHAIN = PROTECTED_SECRETS["updater-signing-key"].keychain;
const signsUpdater = (ctx) => (ctx.platform === "win" || ctx.platform === "mac") && asList(ctx.target?.updater?.artifacts).length > 0 && ctx.target.updater?.kind !== "appinstaller";

const SIGNING_ENV_NAMES = [
  "AZURE_SIGNTOOL_PATH", "SIGNTOOL_PATH", "LOCALAPPDATA", "ProgramFiles(x86)", "AZURE_CODESIGN_DLIB_PATH", "AZURE_ARTIFACT_SIGNING_DLIB_PATH",
  "AZURE_ARTIFACT_SIGNING_METADATA", "AZURE_SIGNING_METADATA", "AZURE_ARTIFACT_SIGNING_ENDPOINT", "AZURE_SIGNING_ENDPOINT", "AZURE_ENDPOINT",
  "AZURE_ARTIFACT_SIGNING_ACCOUNT", "AZURE_SIGNING_ACCOUNT_NAME", "AZURE_ACCOUNT", "AZURE_ARTIFACT_SIGNING_PROFILE", "AZURE_CERTIFICATE_PROFILE_NAME", "AZURE_PROFILE",
  ...SIGNER_ENV,
];

function windowsEnv(ctx) {
  let user = null;
  const userScope = () => {
    if (user) return user;
    user = new Map();
    const list = SIGNING_ENV_NAMES.map((name) => `'${name.replace(/'/g, "''")}'`).join(",");
    const result = ctx.spawn("powershell", ["-NoProfile", "-Command", `@(${list}) | ForEach-Object { $_ + '=' + [Environment]::GetEnvironmentVariable($_,'User') }`], { encoding: "utf8", windowsHide: true, timeout: PROBE_TIMEOUT_MS });
    if (result.status === 0) for (const line of String(result.stdout ?? "").split(/\r?\n/)) { const at = line.indexOf("="); if (at > 0) user.set(line.slice(0, at), line.slice(at + 1).trim()); }
    return user;
  };
  return (name) => (filled(ctx.env[name]) ? ctx.env[name] : userScope().get(name) ?? "");
}

// Compile never signs (GC-A15: the one build is signed at package, and in CI by the release-candidate lane, which holds the signing
// environment). The gate's compile-stage dry run sets RK_ADMISSION_STAGE=compile, and the signing-host rows report notRun there instead of
// demanding signing material on a host that does not sign, such as a GitHub-hosted compile runner (bogusyogi/rightkit#2053).
export const COMPILE_STAGE_DEFER = "signing hosts are checked where the build signs (--to package, or the release-candidate lane in CI), never at compile";
const atCompileStage = (ctx) => ctx.env?.RK_ADMISSION_STAGE === "compile";
// `right-release package` (the sign half) starts no compiler: it asks for no cargo, no rustc and no sccache.
const atSignStage = (ctx) => ctx.env?.RK_ADMISSION_STAGE === "sign";
// `right-release before-compile` asks what a build and a package refuse. What only an upload or the other machine needs is no reason to
// refuse a compile (ScrapeRight and RightPass: no build at all on a host whose upload token was not readable).
const UPLOAD_ONLY = "asked by right-release doctor and upload: no build or package needs it";
const beforeCompile = (ctx) => ctx.env?.RK_ADMISSION_STAGE === "before-compile";
// `right-release build-app` (the build half) stops before any signing or upload: it reads no distribution credential.
const atBuildStage = (ctx) => ctx.env?.RK_ADMISSION_STAGE === "build";

const compareSemver = (a, b) => {
  const pa = String(a ?? "").split(".").map(Number);
  const pb = String(b ?? "").split(".").map(Number);
  for (let i = 0; i < Math.max(pa.length, pb.length); i += 1) {
    const diff = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (diff !== 0) return diff;
  }
  return 0;
};

const AT_HOST_GATE = {
  id: "host-gate",
  tier: "host",
  run(ctx) {
    if (underGateStep(ctx.env)) return { na: "running inside a gate step" };
    if (atCompileStage(ctx)) return { notRun: COMPILE_STAGE_DEFER };
    const located = (ctx.locateManagedGate ?? locateManagedGate)({ env: ctx.env, platform: ctx.hostPlatform, exists: ctx.exists });
    if (!located?.gate) return [located?.problem ?? "the RustRight gate is not installed on this host"];
    const identity = (ctx.verifyManagedGate ?? verifyManagedGate)(located.gate, {
      spawn: ctx.spawn, env: ctx.env, readFile: (file) => ctx.fs.readFileSync(file),
    });
    if (identity?.problem) return [identity.problem];
    if (isSplitTarget(ctx.platform, ctx.config) && compareSemver(identity.version, MIN_GATE_FOR_STORED_APP) < 0) {
      return [`the installed gate is ${identity.version}; split build-app/package requires gate ${MIN_GATE_FOR_STORED_APP} or later`];
    }
    return undefined;
  },
};

const AT_HOST_R2 = {
  id: "host-r2",
  tier: "host",
  run(ctx) {
    if (ctx.config?.distribution?.provider !== "r2-rightapps") return { na: "distribution.provider is not r2-rightapps" };
    if (atCompileStage(ctx)) return { notRun: COMPILE_STAGE_DEFER };
    if (beforeCompile(ctx)) return { notRun: UPLOAD_ONLY };
    if (ctx.mode !== "doctor" && (atSignStage(ctx) || atBuildStage(ctx))) return { notRun: "R2 credentials are checked by doctor and upload" };
    const credentialStore = ctx.credentialStore ?? createCredentialStore({ env: ctx.env, platform: ctx.hostPlatform });
    const options = { env: ctx.env, platform: ctx.hostPlatform, credentialStore };
    const problems = [];
    try { assertPublicationDestinations(ctx.env); } catch (error) { problems.push(error.message); }
    try { resolveCloudflareApiToken(options); } catch (error) { problems.push(error.message); }
    if (asList(ctx.target?.updater?.artifacts).length) {
      try { resolveReleaseToken(options); } catch (error) { problems.push(error.message); }
    }
    return problems.length ? problems : undefined;
  },
};

const AT_HOST_DELL = {
  id: "host-dell",
  tier: "host",
  run(ctx) {
    const wantsDell = (ctx.hostPlatform === "darwin" && Boolean(ctx.config?.targets?.win)) || ctx.env?.RIGHT_RELEASE_CHECK_DELL === "1";
    if (!wantsDell) return { na: "Windows peer check applies on macOS when targets.win is declared" };
    if (beforeCompile(ctx)) return { notRun: UPLOAD_ONLY };
    if (ctx.mode !== "doctor") return { notRun: "Dell SSH reachability is probed by right-release doctor and ship" };
    // The host is named by RIGHT_RELEASE_DELL_HOST or RUSTRIGHT_DELL_HOST; unset, the alias `win` is tried and then `dell`.
    const named = [ctx.env?.RIGHT_RELEASE_DELL_HOST, ctx.env?.RUSTRIGHT_DELL_HOST].find(filled);
    const hosts = named ? [String(named).trim()] : ["win", "dell"];
    let result;
    let host = hosts[0];
    for (host of hosts) {
      result = ctx.spawn("ssh", ["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", host, "echo ok"], { encoding: "utf8", windowsHide: true, timeout: 10_000 });
      if (result?.status === 0) return undefined;
    }
    return { notRun: `Dell host ${host} is unreachable over SSH (tried ${hosts.join(", ")}; ${why(result) || `exit ${result?.status ?? "none"}`}); verify Tailscale/OpenSSH before running Windows release steps` };
  },
};

export const HOST_ROWS = Object.freeze([
  AT_HOST_GATE,
  AT_HOST_R2,
  AT_HOST_DELL,
  {
    id: "host-tools",
    tier: "host",
    run(ctx) {
      const { config, root } = ctx;
      const found = [];
      const packageManager = config.packageManager ?? "pnpm";
      const hasPackageJson = ctx.exists(path.join(root, "package.json"));
      const nativeIos = ctx.nativeIos();
      const projectType = ctx.projectType();
      const required = requiredBuildExecutables({ projectType, packageManager, usesPackageManager: nativeIos ? hasPackageJson : Boolean(config.packageManager) || hasPackageJson, usesCargo: !nativeIos && projectType !== "go" && !atSignStage(ctx) });
      const present = new Set();
      for (const name of required) {
        if (name === "git") continue;
        if (resolveExecutable(name, ctx)) present.add(name);
        else found.push(`required executable not found: ${name}`);
      }
      const engines = /^>=\s*v?(\d+)/.exec(readJson(ctx, path.join(root, "package.json"))?.engines?.node ?? "");
      const nodeMajor = Number((ctx.nodeVersion ?? process.version).replace(/^v/, "").split(".")[0]);
      if (engines && nodeMajor < Number(engines[1])) found.push(`node ${ctx.nodeVersion ?? process.version} is older than the package.json engines.node ${readJson(ctx, path.join(root, "package.json")).engines.node}`);
      if (present.has("pnpm")) {
        const { pin, source } = packageManagerPin(ctx);
        const feedPin = feedOf(ctx).packageManager;
        if (ctx.mode !== "doctor" && pin !== feedPin && source.startsWith("package.json")) found.push(`${config.app ?? "app"} packageManager must be ${feedPin}, got ${pin}`);
        const expected = /^pnpm@(\d+\.\d+\.\d+)/.exec(pin)?.[1];
        const result = probe(ctx, "pnpm", ["--version"]);
        if (failed(result)) found.push(`required command failed: pnpm --version failed: ${why(result)}`);
        else if (expected && result.stdout.trim() !== expected) found.push(`pnpm ${result.stdout.trim()} is installed but ${source} pins pnpm@${expected}; install the pinned version (corepack prepare pnpm@${expected} --activate)`);
      }
      const toolCwd = ctx.releaseSource?.mode === "snapshot" && typeof ctx.releaseSource.checkoutAppRoot === "string" && ctx.exists(ctx.releaseSource.checkoutAppRoot) ? ctx.releaseSource.checkoutAppRoot : ctx.root;
      if (present.has("go")) {
        const result = probe(ctx, "go", ["version"]);
        if (failed(result)) found.push(`required command failed: go version failed: ${why(result)}`);
      }
      if (present.has("cargo")) {
        const result = probe(ctx, "cargo", ["--version"], { cwd: toolCwd });
        if (failed(result)) found.push(`required command failed: cargo --version failed: ${why(result)}`);
      }
      if (present.has("rustc")) {
        const result = probe(ctx, "rustc", ["-vV"], { cwd: toolCwd });
        if (failed(result)) found.push(`required command failed: rustc -vV failed: ${why(result)}`);
        else {
          const release = /^release:\s*(\S+)/m.exec(result.stdout)?.[1];
          const pinned = rustToolchainChannel(ctx);
          if (pinned && release && /^\d+\.\d+(?:\.\d+)?$/.test(pinned.channel) && release !== pinned.channel && !release.startsWith(`${pinned.channel}.`)) {
            found.push(`rustc ${release} is installed but ${path.relative(ctx.root, pinned.file).replaceAll("\\", "/") || pinned.file} selects ${pinned.channel}; install it (rustup toolchain install ${pinned.channel})`);
          }
        }
      }
      return found;
    },
  },
  {
    id: "host-secret-env",
    tier: "host",
    run(ctx) {
      const { env, platform, target } = ctx;
      const managed = isManagedHost(env);
      const found = [];
      const updater = signsUpdater(ctx);
      const notarizes = platform === "mac" && Boolean(target?.notarize) && target.notarize.profile === undefined;
      if (!updater && !notarizes) return { na: "the target signs no updater artifact and names its notary profile" };
      if (updater) {
        for (const name of UPDATER_ENV) {
          for (const key of Object.keys(env).filter((candidate) => candidate.toUpperCase() === name && filled(env[candidate]))) {
            found.push(managed ? new ManagedHostEnvSecretError(name).message : `updater signing key/password must come from the OS credential provider (${key} is set in the environment; unset it)`);
          }
        }
      }
      if (notarizes && managed) for (const name of NOTARY_ENV) if (filled(env[name])) found.push(new ManagedHostEnvSecretError(name).message);
      return found;
    },
  },
  {
    id: "host-updater-credential",
    tier: "host",
    run(ctx) {
      if (!signsUpdater(ctx)) return { na: "the target does not sign updater artifacts" };
      if (atCompileStage(ctx) || atBuildStage(ctx)) return { notRun: COMPILE_STAGE_DEFER };
      if (providerPlatformOf(ctx.hostPlatform) !== ctx.platform) return { notRun: `the updater credential provider is resolved on the ${ctx.platform === "win" ? "Windows" : "Mac"} host that signs` };
      let provider;
      try { provider = (ctx.updaterCredentialProvider ?? updaterCredentialProvider)({ env: ctx.env, hostPlatform: ctx.hostPlatform }).file; } catch (error) {
        if (error instanceof CredentialProviderError) return [error.message];
        throw error;
      }
      if (ctx.hostPlatform === "win32") {
        const account = os.userInfo().username;
        // Windows Credential Manager answers only inside a logon session (code 1312 over plain SSH): on a real Windows host reached over SSH the status read runs in the desktop session.
        const overDesktop = ctx.hostPlatform === "win32" && overSsh(ctx.processEnv ?? ctx.env);
        const asked = (overDesktop ? (ctx.desktopRun ?? desktopSessionRun) : ctx.spawn)(provider, ["status", "--namespace", PROTECTED_SECRETS["updater-signing-key"].keychain, "--account", account], { encoding: "utf8", windowsHide: true, shell: false, timeout: PROBE_TIMEOUT_MS });
        let present = null;
        try { present = JSON.parse(String(asked.stdout ?? "")).present; } catch { present = null; }
        if (present === false) return [`the updater signing key is not in this host's credential store (account ${account}); store it once with: ${protectedSecretStoreCommand("updater-signing-key", "win32", { provider, env: ctx.env })}`];
        if (present !== true) return [`the credential provider could not report whether the updater signing key is stored (exit ${asked.status ?? "unavailable"})`];
      }
      return undefined;
    },
  },
  {
    id: "host-signing-win",
    tier: "host",
    run(ctx) {
      const { platform, target } = ctx;
      const contracts = [WINDOWS_NSIS_SIGNING_CONTRACT, WINDOWS_PAYLOAD_SIGNING_CONTRACT, WINDOWS_PORTABLE_SIGNING_CONTRACT, MSIX_SIGNING_CONTRACT];
      if (platform !== "win" || !contracts.includes(target?.signingContract)) return { na: "not a Windows target signed through sign-windows.mjs" };
      if (atCompileStage(ctx) || atBuildStage(ctx)) return { notRun: COMPILE_STAGE_DEFER };
      if (ctx.hostPlatform !== "win32") return { notRun: "the Windows signing prerequisites (signtool, Azure Artifact Signing) are probed on the Windows host that signs" };
      const env = windowsEnv(ctx);
      const join = path.win32.join;
      const found = [];
      const firstExisting = (candidates) => candidates.find((candidate) => candidate && ctx.exists(candidate));
      const kits = (bin) => {
        if (!ctx.exists(bin)) return [];
        return ctx.fs.readdirSync(bin, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map((entry) => join(bin, entry.name, "x64", "signtool.exe")).sort().reverse();
      };
      const signtool = firstExisting([
        env("AZURE_SIGNTOOL_PATH"), env("SIGNTOOL_PATH"),
        ...kits(join(env("LOCALAPPDATA") || "", "AzureArtifactSigningTools", "Microsoft.Windows.SDK.BuildTools", "bin")),
        ...kits(join(env("ProgramFiles(x86)") || "C:\\Program Files (x86)", "Windows Kits", "10", "bin")),
      ]);
      if (!signtool) found.push("signtool.exe not found; set AZURE_SIGNTOOL_PATH or install Windows SDK Build Tools");
      const dlib = firstExisting([
        env("AZURE_CODESIGN_DLIB_PATH"),
        env("AZURE_ARTIFACT_SIGNING_DLIB_PATH"),
        join(env("LOCALAPPDATA") || "", "AzureArtifactSigningTools", "Microsoft.ArtifactSigning.Client", "bin", "x64", "Azure.CodeSigning.Dlib.dll"),
        "C:\\Program Files\\Microsoft Azure Artifact Signing Client Tools\\x64\\Azure.CodeSigning.Dlib.dll",
        "C:\\Program Files (x86)\\Microsoft\\ArtifactSigningClientTools\\bin\\x64\\Azure.CodeSigning.Dlib.dll",
      ]);
      if (!dlib) found.push("Azure.CodeSigning.Dlib.dll not found; set AZURE_CODESIGN_DLIB_PATH or install Azure Artifact Signing Client Tools");
      const metadata = env("AZURE_ARTIFACT_SIGNING_METADATA") || env("AZURE_SIGNING_METADATA");
      if (metadata) {
        if (!ctx.exists(metadata)) found.push(`metadata file not found: ${metadata}`);
      } else {
        const endpoint = env("AZURE_ARTIFACT_SIGNING_ENDPOINT") || env("AZURE_SIGNING_ENDPOINT") || env("AZURE_ENDPOINT");
        const account = env("AZURE_ARTIFACT_SIGNING_ACCOUNT") || env("AZURE_SIGNING_ACCOUNT_NAME") || env("AZURE_ACCOUNT");
        const profile = env("AZURE_ARTIFACT_SIGNING_PROFILE") || env("AZURE_CERTIFICATE_PROFILE_NAME") || env("AZURE_PROFILE");
        if (!endpoint || !account || !profile) found.push("set AZURE_ARTIFACT_SIGNING_ENDPOINT, AZURE_ARTIFACT_SIGNING_ACCOUNT, and AZURE_ARTIFACT_SIGNING_PROFILE");
      }
      // The signer is one service principal read offline: three variables, a PEM and its expiry (a warning under 30 days, a failure once expired).
      const credential = checkSignerCredential({ env, exists: ctx.exists, readFile: (file) => ctx.fs.readFileSync(file, "utf8"), now: ctx.now ?? Date.now() });
      found.push(...credential.problems);
      return credential.warnings.length ? { findings: found, warn: credential.warnings.join("; ") } : found;
    },
  },
  {
    // The leak scan is mandatory and needs this machine's private blocklist (orthic#35, K7). Without it every package run
    // failed only at the end, after the whole build and signing (HR, 18 December 2026); admission names it first.
    id: "host-hardening-blocklist",
    tier: "host",
    run(ctx) {
      if (atCompileStage(ctx) || atBuildStage(ctx)) return { notRun: COMPILE_STAGE_DEFER };
      try { (ctx.loadHardeningBlocklist ?? loadHardeningBlocklist)(ctx.hardeningBlocklistPath ?? defaultHardeningBlocklistPath()); }
      catch (error) { return [error.message]; }
      return undefined;
    },
  },
  {
    id: "host-signing-mac",
    tier: "host",
    run(ctx) {
      const { platform, target, env } = ctx;
      if (platform !== "mac") return { na: "not a macOS target" };
      // build-app reads no credential and signs nothing (rightkit#2453); before-compile asks this row before any compile.
      if (atCompileStage(ctx) || atBuildStage(ctx)) return { notRun: COMPILE_STAGE_DEFER };
      const found = [];
      const pinned = target?.signingIdentity;
      if (pinned !== undefined && (typeof pinned !== "string" || !pinned.startsWith("Developer ID Application: "))) found.push("targets.mac.signingIdentity must be the full certificate name, \"Developer ID Application: <name> (<team>)\"");
      const configured = env.APPLE_DEVELOPER_ID?.trim();
      if (pinned && configured && configured !== pinned) found.push(`APPLE_DEVELOPER_ID names "${configured}" but targets.mac.signingIdentity pins "${pinned}"; unset APPLE_DEVELOPER_ID or set it to the pinned name`);
      const notPinned = (keychain) => `signing certificate "${pinned}" (targets.mac.signingIdentity) is not a valid identity in ${keychain}; import it with its private key on this Mac`;
      const noUpdaterKey = `the updater signing key is not in the login keychain (service ${UPDATER_KEYCHAIN}, account ${os.userInfo().username}); store it once with: ${protectedSecretStoreCommand("updater-signing-key", "darwin", { env })}`;
      const onMac = ctx.hostPlatform === "darwin";
      let session = { guiRunner: false, reason: "direct" };
      if (onMac) {
        try { session = (ctx.detectMacSigningSession ?? detectMacSigningSession)({ env, run: ctx.spawn }); }
        catch (error) { if (error?.code !== "MAC_SIGNING_SESSION_UNKNOWN") found.push(error.message); }
      }
      let inconclusive = null;
      let profile = null;
      let auth = null;
      if (target?.notarize) {
        try {
          auth = notarytoolAuthArgs({ profile: target.notarize.profile, env });
          if (auth[0] === "--keychain-profile") profile = auth[1];
        } catch (error) { if (!(error instanceof ManagedHostEnvSecretError)) found.push(error.message); }
      }
      const updaterKey = signsUpdater(ctx);
      if (onMac && session.guiRunner) {
        const stale = (ctx.staleSigningAgentFiles ?? staleSigningAgentFiles)();
        if (stale.length) found.push(`the Aqua signing agent runs older copies of ${stale.join(", ")} than this @rightkit/release; reinstall it once from the Mac desktop: right-release signing-agent install`);
        try {
          const probe = (ctx.probeSigningAgent ?? ((req) => requestSigningAgentSync(req)))({ schema: 1, type: "probe", ...(profile ? { profile } : {}), ...(pinned ? { identity: pinned } : {}), ...(updaterKey ? { updaterKey: true } : {}) });
          if (probe?.hasDeveloperId === false) found.push("Developer ID Application signing identity is missing from the Aqua login keychain");
          if (probe?.keychainOk === false) found.push("Aqua login keychain is locked or unreadable from the signing agent");
          if (profile && probe?.notaryOk === false) found.push(`Apple did not confirm notarytool keychain profile ${profile} from the Aqua Keychain; check it on the Mac desktop with: xcrun notarytool history --keychain-profile ${profile} (store it with: xcrun notarytool store-credentials ${profile})`);
          if (pinned && probe?.identityOk !== true) found.push(notPinned("the Aqua login keychain"));
          if (updaterKey && probe?.updaterKeyOk !== true) found.push(noUpdaterKey);
        } catch (error) {
          found.push(`macOS signing/notary readiness in SSH/non-Aqua session requires the Aqua signing agent (${error.message})`);
        }
      } else if (onMac) {
        const listed = pinned ? ctx.spawn("security", ["find-identity", "-v", "-p", "codesigning"], { encoding: "utf8", windowsHide: true }) : null;
        if (listed && (listed.status !== 0 || !String(listed.stdout ?? "").includes(`"${pinned}"`))) found.push(notPinned("the Keychain"));
        else { try { resolveMacosDeveloperIdIdentity({ env, run: ctx.spawn }); } catch (error) { found.push(error.message); } }
        // Existence only: without -w the key is never read. A key in the environment is what the signer would use instead.
        if (updaterKey && !env.TAURI_SIGNING_PRIVATE_KEY) {
          const stored = ctx.spawn("security", ["find-generic-password", "-a", os.userInfo().username, "-s", UPDATER_KEYCHAIN], { encoding: "utf8", windowsHide: true });
          if (stored.status !== 0) found.push(noUpdaterKey);
        }
      }
      // Apple is asked even when the Keychain holds the profile: a revoked or expired password is stored all the same.
      // In an SSH session the agent asks for a Keychain profile; an API key needs no Keychain and is asked from here.
      if (onMac && auth && !(session.guiRunner && profile)) {
        const asked = ctx.spawn("xcrun", ["notarytool", "history", ...auth, "--output-format", "json"], { encoding: "utf8", windowsHide: true, maxBuffer: CAPTURE_MAX_BUFFER });
        const stopped = stoppedByThisTool(asked);
        if (stopped) inconclusive = `notarytool history ${stopped}`;
        else if (asked.error || asked.status !== 0) {
          const output = `${asked.stdout ?? ""}\n${asked.stderr ?? ""}`;
          if (profile && /no keychain password item found/i.test(output)) found.push(`notarytool keychain profile ${profile} is not stored in the Keychain; store it once with: xcrun notarytool store-credentials ${profile}`);
          else found.push(`Apple did not confirm the notary ${profile ? `keychain profile ${profile}` : "API key"} (${tail(output, 2) || asked.error?.message || "no answer"}); notarization would fail. Check it with: xcrun notarytool history${profile ? ` --keychain-profile ${profile}` : " --key <path> --key-id <id> --issuer <id>"}`);
        }
      }
      if (found.length > 0) return found;
      if (!onMac) return { notRun: "the Developer ID identity, notary credential and updater key are probed on the Mac that signs" };
      return inconclusive ? { notRun: inconclusive } : undefined;
    },
  },
  {
    id: "host-preflight-env",
    tier: "host",
    run(ctx) {
      const preflight = ctx.target?.preflight;
      if (!preflight || (!asList(preflight.env).length && !asList(preflight.executables).length && !asList(preflight.commands).length)) return { na: "the target declares no preflight requirements" };
      const found = [];
      const notRun = [];
      for (const name of asList(preflight.executables)) if (!resolveExecutable(name, ctx)) found.push(`required executable not found: ${name}`);
      for (const name of asList(preflight.env)) if (!ctx.env[name]) found.push(`missing required environment variable: ${name}`);
      for (const command of asList(preflight.commands)) {
        const result = ctx.spawn(command.cmd, command.args ?? [], { cwd: path.resolve(ctx.root, command.cwd ?? "."), env: ctx.env, encoding: "utf8", windowsHide: true, shell: false, maxBuffer: CAPTURE_MAX_BUFFER });
        const stopped = stoppedByThisTool(result);
        if (stopped) notRun.push(`preflight command ${command.cmd} ${stopped}`);
        else if (result.error || result.status !== 0) found.push(`${command.cmd} exited ${result.status ?? result.error?.message}`);
      }
      return verdict(found, notRun);
    },
  },
  {
    id: "host-cache-mode",
    tier: "host",
    run(ctx) {
      if (atSignStage(ctx)) return { na: "the sign half has no build cache" };
      if (ctx.projectType() === "go") return { na: "Go builds use the Go toolchain cache" };
      if (ctx.projectType() === "swiftpm" || ctx.nativeIos()) return { na: "SwiftPM and native iOS builds plan their own cache" };
      let mode;
      try { mode = resolveReleaseCacheMode({ requested: ctx.env.RIGHT_RELEASE_CACHE_MODE, platform: ctx.platform, env: ctx.env }); } catch (error) { return [error.message]; }
      if (brokerManagedHost(ctx.env, ctx.hostPlatform, ctx.exists)) return { na: "broker-managed host: the broker owns CARGO_TARGET_DIR and the shared-cache checks are skipped" };
      if (mode !== "shared") return { na: `cache mode ${mode} needs no sccache` };
      const result = probe(ctx, "sccache", ["--version"]);
      const version = /sccache\s+(\d+)\.(\d+)\.(\d+)/i.exec(result.found && !failed(result) ? result.stdout : "");
      if (!version || (Number(version[1]) === 0 && Number(version[2]) < 15)) return [sccacheRefusal(version ? version.slice(1).join(".") : null)];
      return undefined;
    },
  },
  {
    id: "media-sidecar-catalog",
    tier: "host",
    after: ["build-inputs", "media-sidecar-plan"],
    run(ctx) {
      if (ctx.target.mediaSidecar === undefined || (ctx.platform !== "mac" && ctx.platform !== "win")) return { na: "the target declares no mediaSidecar" };
      if (atSignStage(ctx)) return { na: "the build half read the sidecar catalog (it needs cargo metadata, which the sign half never starts)" };
      let sidecar;
      try { sidecar = validateMediaSidecarConfig(ctx.target.mediaSidecar, { platform: ctx.platform }); } catch { return { skipped: "an invalid mediaSidecar configuration is reported by the media-sidecar rule" }; }
      if (sidecar.catalog) return { na: "the config names the catalog; the media-sidecar-plan row reads it" };
      const inputs = ctx.buildInputs();
      if (!inputs.ok) return { skipped: "build-inputs is reported on its own" };
      const layout = inputs.value.nativeLayout;
      if (!layout) return { skipped: "media-sidecar-plan reports the missing native Cargo manifest" };
      const cargo = (args, options) => runCargoSync(args, { ...options, env: ctx.env }, { platform: ctx.hostPlatform, exists: ctx.exists, spawn: ctx.spawn });
      try {
        const loaded = loadSidecarCatalog({ config: sidecar, root: ctx.root, manifestPath: layout.manifestPath, read: (file) => ctx.fs.readFileSync(file), crateFor: (manifestPath) => cargoFfmpegCrate(manifestPath, { run: cargo }) });
        planMediaSidecar({ config: sidecar, ...loaded, root: ctx.root });
      } catch (error) { return [`${ctx.config?.app ?? "app"} ${ctx.platform} mediaSidecar: [${error.code ?? "ERROR"}] ${error.message}`]; }
      return undefined;
    },
  },
  {
    id: "declared-checks-run",
    tier: "host",
    needsTarget: false,
    async run(ctx) {
      const checks = asList(ctx.config.checks).filter((script) => typeof script === "string");
      if (checks.length === 0) return { na: "the config declares no checks" };
      if (ctx.skipChecks) return { na: "the declared checks are skipped" };
      if (ctx.mode !== "doctor") return { skipped: "the build runs the declared checks after its install" };
      const workdir = path.resolve(ctx.root, ctx.config.workdir ?? ".");
      if (!ctx.exists(path.join(workdir, "node_modules"))) return { notRun: `not installed: no node_modules in ${workdir}, so ${checks.join(", ")} cannot run` };
      const packageManager = ctx.config.packageManager ?? "pnpm";
      const { absoluteMs } = releaseProgressLimits(ctx.env);
      const found = [];
      const notRun = [];
      for (const script of checks) {
        try {
          await runConfiguredChecks({
            packageManager, checks: [script], workdir,
            run: async (pm, name, cwd) => {
              const result = probe({ ...ctx, root: cwd }, pm, ["run", name], { cwd, timeout: absoluteMs, maxBuffer: CAPTURE_MAX_BUFFER });
              if (!result.found) throw new Error(`required executable not found: ${pm}`);
              const stopped = stoppedByThisTool(result, absoluteMs);
              if (stopped) throw new CheckStopped(`check ${JSON.stringify(name)} ${stopped}; the build runs it to its end, so run it yourself: ${pm} run ${name}`);
              if (failed(result)) throw new Error(`check ${JSON.stringify(name)} failed (${pm} run ${name} exited ${result.status ?? result.error?.message ?? result.signal}):\n${tail(`${result.stdout}\n${result.stderr}`)}`);
            },
          });
        } catch (error) { (error instanceof CheckStopped ? notRun : found).push(error.message); }
      }
      return verdict(found, notRun);
    },
  },
]);

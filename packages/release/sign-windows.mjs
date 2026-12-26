#!/usr/bin/env node
import { assertNoPrivateDevEntry } from "./qa-control-scan.mjs";
import { invokedDirectly } from "./invoked-directly.mjs";
import { createHash, randomUUID } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { RELEASE_CHILD_TIMEOUT_MS, releaseChildSync } from "./release-child.mjs";
import { fileURLToPath, pathToFileURL } from "node:url";
import { azureCliCandidates, signingEnv } from "./signing-env.mjs";
import { checkSignerCredential, SIGNER_ENV, SIGNER_NAME } from "./signer-credential.mjs";
import { WINDOWS_SIGNER_SUBJECT } from "./signing-identity.mjs";


export { WINDOWS_SIGNER_SUBJECT };

// Only EnvironmentCredential (the service principal's certificate) may answer: every other source is excluded, so the Dlib fails at once with the real HTTP or auth status.
const EXCLUDE_CREDENTIALS = [
  "ManagedIdentityCredential",
  "WorkloadIdentityCredential",
  "SharedTokenCacheCredential",
  "VisualStudioCredential",
  "VisualStudioCodeCredential",
  "AzureCliCredential",
  "AzurePowerShellCredential",
  "AzureDeveloperCliCredential",
  "InteractiveBrowserCredential",
];

export class WindowsSigningError extends Error {
  constructor(message, { exitCode = 1, silent = false } = {}) {
    super(message);
    this.name = "WindowsSigningError";
    this.code = "WINDOWS_SIGNING_FAILED";
    this.exitCode = exitCode;
    this.silent = silent;
  }
}
const fail = (message) => { throw new WindowsSigningError(message); };

export const CREDENTIAL_UNAVAILABLE_CODE = "SIGN_WINDOWS_CREDENTIAL_UNAVAILABLE";
export class WindowsSigningCredentialError extends WindowsSigningError {
  constructor(problems) {
    super(`${CREDENTIAL_UNAVAILABLE_CODE}: ${problems.join("; ")}. Windows signing authenticates as ${SIGNER_NAME} (${SIGNER_ENV.join(", ")}); nobody signs in for it`);
    this.code = CREDENTIAL_UNAVAILABLE_CODE;
  }
}

export function windowsSigningContext({ processEnv = process.env, run: given, exists = existsSync, platform = process.platform, userEnvReader, quiet = false } = {}) {
  // The signer is a service principal read from the environment: plain SSH, a redirected profile and the desktop all sign the same way, so nothing is run elsewhere.
  const run = given ?? releaseChildSync;
  const userEnvCache = new Map();
  const readUserEnv = userEnvReader ?? ((name) => {
    const quoted = name.replace(/'/g, "''");
    // Reading the user's registry environment needs no logon session, so this never goes through the desktop-session task.
    const result = releaseChildSync("powershell", ["-NoProfile", "-Command", `[Environment]::GetEnvironmentVariable('${quoted}','User')`], { encoding: "utf8", windowsHide: true }, "quick");
    return result.status === 0 ? String(result.stdout ?? "").trim() : "";
  });
  const userEnv = (name) => {
    if (!userEnvCache.has(name)) userEnvCache.set(name, readUserEnv(name));
    return userEnvCache.get(name);
  };
  const env = (name) => processEnv[name] || userEnv(name);
  const findFirst = (candidates) => candidates.find((candidate) => candidate && exists(candidate));
  const windowsKitCandidates = (bin) => {
    if (!exists(bin)) return [];
    return readdirSync(bin, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map((entry) => path.join(bin, entry.name, "x64", "signtool.exe")).sort().reverse();
  };
  const signtoolCandidates = () => [
    ...windowsKitCandidates(path.join(env("LOCALAPPDATA") || "", "AzureArtifactSigningTools", "Microsoft.Windows.SDK.BuildTools", "bin")),
    ...windowsKitCandidates(path.join(env("ProgramFiles(x86)") || "C:\\Program Files (x86)", "Windows Kits", "10", "bin")),
  ];
  // The signer variables reach signtool even when this process was started where the user registry environment was not loaded (a redirected profile).
  const childEnv = { ...signingEnv(processEnv, env), ...Object.fromEntries(SIGNER_ENV.map((name) => [name, env(name)]).filter(([, value]) => value)) };
  const runTool = (cmd, runArgs) => {
    const result = run(cmd, runArgs, { env: childEnv, encoding: "utf8", windowsHide: true, timeout: RELEASE_CHILD_TIMEOUT_MS.long });
    if (!quiet) {
      if (result.stdout) process.stdout.write(result.stdout);
      if (result.stderr) process.stderr.write(result.stderr);
    }
    if (result.status !== 0) throw new WindowsSigningError(`${path.basename(cmd)} ${runArgs[0]} failed (exit ${result.status ?? "unavailable"})${quiet ? `: ${String(result.stderr || result.stdout || result.error?.message || "").trim()}` : ""}`, { exitCode: result.status ?? 1, silent: !quiet });
    return `${result.stdout ?? ""}\n${result.stderr ?? ""}`;
  };
  const checkCredential = ({ now = Date.now() } = {}) => checkSignerCredential({ env, exists, readFile: (file) => readFileSync(file, "utf8"), now });
  return { env, platform, exists, findFirst, signtoolCandidates, run: runTool, checkCredential };
}

export function requireSignerCredential(ctx = windowsSigningContext({ quiet: true }), { log = (line) => process.stderr.write(`${line}\n`) } = {}) {
  const state = ctx.checkCredential();
  for (const warning of state.warnings) log(`[sign-windows] ${warning}`);
  if (!state.ok) throw new WindowsSigningCredentialError(state.problems);
  return state;
}

function assertVerification(file, output) {
  if (!/^[ \t]*successfully verified\b/im.test(output)) fail(`Authenticode verification did not report Valid for ${file}`);
  if (!/(?:timestamp|time stamped|timestamped)/i.test(output)) fail(`Authenticode timestamp is missing for ${file}`);
  const lines = String(output).replace(/\r\n?/g, "\n").replace(/\t/g, "    ").split("\n");
  const headers = lines.flatMap((line, index) => line.trim() === "Signing Certificate Chain:" ? [index] : []);
  const invalidChain = () => fail(`Authenticode signing certificate chain is missing, malformed or ambiguous for ${file}`);
  if (headers.length !== 1 || lines[headers[0]] !== "Signing Certificate Chain:") invalidChain();
  let depth = 0;
  let leaf = null;
  let ended = false;
  for (const line of lines.slice(headers[0] + 1)) {
    if (!line.trim()) continue;
    if (!/^ /.test(line)) {
      if (!/^(?:The signature is (?:timestamped|time stamped):|Timestamp(?: Verified by:|:)|Successfully verified\b|Cross Certificate Chain:)/i.test(line)) invalidChain();
      ended = true;
      break;
    }
    const subject = /^( +)Issued to:[ ]*(\S(?:.*\S)?)[ ]*$/.exec(line);
    if (subject) {
      if (subject[1].length !== depth + 4) invalidChain();
      depth = subject[1].length;
      leaf = subject[2];
    } else {
      const field = /^( +)(?:Issued by|Expires|SHA1 hash):[ ]*\S.*$/.exec(line);
      if (!field || field[1].length !== depth || depth === 0) invalidChain();
    }
  }
  if (!ended || leaf === null) invalidChain();
  if (leaf !== "Damned Ventures LLC") throw Object.assign(new WindowsSigningError(`Authenticode subject must be Damned Ventures LLC for ${file}, found ${leaf}`), { signerFound: leaf });
  return { authenticode: "Valid", subject: "CN=Damned Ventures LLC", timestampPresent: true };
}

function fileEvidence(file) {
  const bytes = readFileSync(file);
  return { sha256: createHash("sha256").update(bytes).digest("hex"), sizeBytes: statSync(file).size };
}

export const assertWindowsVerification = assertVerification;

function requireSigntool(ctx) {
  const signtool = ctx.findFirst([ctx.env("AZURE_SIGNTOOL_PATH"), ctx.env("SIGNTOOL_PATH"), ...ctx.signtoolCandidates()]);
  if (!signtool) fail("signtool.exe not found; set AZURE_SIGNTOOL_PATH or install Windows SDK Build Tools");
  return signtool;
}

function requireWindowsHost(ctx, files) {
  if (ctx.platform !== "win32") fail("Windows signing must run on Windows");
  for (const file of files) if (!ctx.exists(file)) fail(`missing file: ${file}`);
}

export function verifyWindowsFiles(files, { ctx = windowsSigningContext() } = {}) {
  const absolute = files.map((file) => path.resolve(file));
  requireWindowsHost(ctx, absolute);
  const signtool = requireSigntool(ctx);
  return absolute.map((file) => ({ file, ...assertVerification(file, ctx.run(signtool, ["verify", "/pa", "/v", file])) }));
}

// Whether `file` carries a valid Authenticode signature, by anyone: an installer also carries other publishers' programs. Throws when
// the verifier cannot run, which says nothing about the file.
export function hasValidAuthenticode(file, { ctx = windowsSigningContext({ quiet: true }) } = {}) {
  const absolute = path.resolve(file);
  requireWindowsHost(ctx, [absolute]);
  const signtool = requireSigntool(ctx);
  try {
    ctx.run(signtool, ["verify", "/pa", absolute]);
    return true;
  } catch (error) {
    if (!(error instanceof WindowsSigningError) || /\(exit unavailable\)/.test(error.message)) throw error;
    return false;
  }
}

// bogusyogi/rightkit#2302: every file the release re-signed in place is read again, from the bytes now on disk, before anything is sealed.
/** What templates/nsis-in-place-upgrade.nsi reads to have makensis sign the uninstaller it writes with this signer. */
export const uninstallerSigningEnv = () => {
  // One record per release, gone when the release's process ends.
  const record = path.join(os.tmpdir(), `right-uninstaller-signed-${randomUUID()}`);
  process.once("exit", () => rmSync(record, { force: true }));
  return {
    RIGHT_RELEASE_SIGN_UNINSTALLER: "1",
    RIGHT_RELEASE_NODE: process.execPath,
    RIGHT_RELEASE_SIGN_WINDOWS: fileURLToPath(new URL("./sign-uninstaller.mjs", import.meta.url)),
    RIGHT_RELEASE_UNINSTALLER_PROOF: record,
  };
};

export class SignedInPlaceError extends Error {
  constructor(code, file, found) {
    super(`${code}: ${file} was re-signed in place and is not admitted: ${found}. It must carry a valid, timestamped Authenticode signature by ${WINDOWS_SIGNER_SUBJECT}; nothing was sealed`);
    this.name = "SignedInPlaceError";
    this.code = code;
    this.file = file;
  }
}

const SIGNABLE = /\.(exe|dll|node|pyd|sys|ocx|scr|msi|msix)$/i;

// The stored unsigned binaries whose bytes are no longer what the gate stored: whoever rewrote one (the release tool, an app's package hook)
// owes it a signature. `expected` is the gate's digest map without its `app/` prefix, `resolve` the mapping the files were restored with.
export function rewrittenStoredBinaries({ payload, expected, resolve }) {
  const out = [];
  for (const entry of payload) {
    for (const [key, digest] of Object.entries(expected)) {
      if (key !== entry.store && !key.startsWith(`${entry.store}/`)) continue;
      if (!SIGNABLE.test(key)) continue;
      const root = resolve(entry.restoreTo);
      const file = key === entry.store ? root : path.join(root, ...key.slice(entry.store.length + 1).split("/"));
      // A stored file packaging removed was not re-signed: there are no bytes of it left at this path to ship.
      if (existsSync(file) && fileEvidence(file).sha256 !== digest) out.push(file);
    }
  }
  return out;
}

export function assertSignedInPlace(files, { ctx = windowsSigningContext({ quiet: true }) } = {}) {
  const absolute = [...new Set(files.map((file) => path.resolve(file)))];
  if (!absolute.length) return [];
  const blocked = (file, why) => new SignedInPlaceError("RK_SIGNED_IN_PLACE_BLOCKED", file, `blocked, the signature cannot be checked: ${why}`);
  if (ctx.platform !== "win32") throw blocked(absolute[0], "the Authenticode verifier runs only on Windows");
  try { requireSigntool(ctx); } catch (error) { throw blocked(absolute[0], error.message); }
  return absolute.map((file) => {
    if (!ctx.exists(file)) throw new SignedInPlaceError("RK_SIGNED_IN_PLACE_MISSING", file, "the file is no longer there");
    try {
      return verifyWindowsFiles([file], { ctx })[0];
    } catch (error) {
      if (error.signerFound !== undefined) throw new SignedInPlaceError("RK_SIGNED_IN_PLACE_WRONG_SIGNER", file, `it is signed by ${error.signerFound}`);
      // A verifier that never ran (spawn failure) says nothing about the file.
      if (!(error instanceof WindowsSigningError) || /\(exit unavailable\)/.test(error.message)) throw blocked(file, error.message);
      if (/No signature found/i.test(error.message)) throw new SignedInPlaceError("RK_SIGNED_IN_PLACE_UNSIGNED", file, "it carries no signature");
      throw new SignedInPlaceError("RK_SIGNED_IN_PLACE_INVALID", file, error.message);
    }
  });
}

// The worker's check, after its last signing step: what it signed or saw a hook rewrite (`signed`), and every stored binary whose bytes changed.
export function assertWindowsRunSigned({ platform, dryRun = false, signed, storedInput, resolve, verify = assertSignedInPlace }) {
  if (platform !== "win" || dryRun) return [];
  const stored = storedInput ? rewrittenStoredBinaries({ payload: storedInput.document.payload, expected: storedInput.receipt.expected, resolve }) : [];
  return verify([...signed, ...stored]);
}

// The seal's check, on the copies that are sealed: the app's preSeal hook runs after the worker's check and may replace any artifact.
export function assertSealedWindowsBinaries({ platform, files, verify = assertSignedInPlace }) {
  return platform === "win" ? verify(files.filter((file) => SIGNABLE.test(file))) : [];
}

export function signWindowsFiles(files, { ctx = windowsSigningContext(), receiptPath = null } = {}) {
  const absolute = files.map((file) => path.resolve(file));
  assertNoPrivateDevEntry(absolute, "Windows production signing");
  requireWindowsHost(ctx, absolute);
  requireSignerCredential(ctx);
  const signtool = requireSigntool(ctx);
  const dlib = ctx.findFirst([
    ctx.env("AZURE_CODESIGN_DLIB_PATH"),
    ctx.env("AZURE_ARTIFACT_SIGNING_DLIB_PATH"),
    path.join(ctx.env("LOCALAPPDATA") || "", "AzureArtifactSigningTools", "Microsoft.ArtifactSigning.Client", "bin", "x64", "Azure.CodeSigning.Dlib.dll"),
    "C:\\Program Files\\Microsoft Azure Artifact Signing Client Tools\\x64\\Azure.CodeSigning.Dlib.dll",
    "C:\\Program Files (x86)\\Microsoft\\ArtifactSigningClientTools\\bin\\x64\\Azure.CodeSigning.Dlib.dll",
  ]);
  if (!dlib) fail("Azure.CodeSigning.Dlib.dll not found; set AZURE_CODESIGN_DLIB_PATH or install Azure Artifact Signing Client Tools");
  const tempDir = mkdtempSync(path.join(os.tmpdir(), "right-sign-"));
  const evidence = [];
  // The receipt is rewritten after each verified file, atomically: a run cut off mid-way keeps a record of what it signed.
  const absoluteReceipt = receiptPath ? path.resolve(receiptPath) : null;
  if (absoluteReceipt) mkdirSync(path.dirname(absoluteReceipt), { recursive: true });
  try {
    const metadata = metadataPath(ctx, tempDir);
    for (const file of absolute) {
      const before = fileEvidence(file);
      ctx.run(signtool, ["sign", "/v", "/fd", "SHA256", "/tr", "http://timestamp.acs.microsoft.com", "/td", "SHA256", "/dlib", dlib, "/dmdf", metadata, file]);
      const verification = assertVerification(file, ctx.run(signtool, ["verify", "/pa", "/v", file]));
      evidence.push({ file, before, after: fileEvidence(file), ...verification });
      if (absoluteReceipt) {
        const temp = `${absoluteReceipt}.tmp-${process.pid}`;
        writeFileSync(temp, `${JSON.stringify({ schema: 1, files: evidence }, null, 2)}\n`);
        renameSync(temp, absoluteReceipt);
      }
    }
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
  return evidence;
}

function metadataPath(ctx, dir) {
  const existing = ctx.env("AZURE_ARTIFACT_SIGNING_METADATA") || ctx.env("AZURE_SIGNING_METADATA");
  if (existing) {
    if (!ctx.exists(existing)) fail(`metadata file not found: ${existing}`);
    return existing;
  }
  const Endpoint = ctx.env("AZURE_ARTIFACT_SIGNING_ENDPOINT") || ctx.env("AZURE_SIGNING_ENDPOINT") || ctx.env("AZURE_ENDPOINT");
  const CodeSigningAccountName = ctx.env("AZURE_ARTIFACT_SIGNING_ACCOUNT") || ctx.env("AZURE_SIGNING_ACCOUNT_NAME") || ctx.env("AZURE_ACCOUNT");
  const CertificateProfileName = ctx.env("AZURE_ARTIFACT_SIGNING_PROFILE") || ctx.env("AZURE_CERTIFICATE_PROFILE_NAME") || ctx.env("AZURE_PROFILE");
  if (!Endpoint || !CodeSigningAccountName || !CertificateProfileName) {
    fail("set AZURE_ARTIFACT_SIGNING_ENDPOINT, AZURE_ARTIFACT_SIGNING_ACCOUNT, and AZURE_ARTIFACT_SIGNING_PROFILE");
  }
  const file = path.join(dir, "metadata.json");
  writeFileSync(file, `${JSON.stringify({ Endpoint, CodeSigningAccountName, CertificateProfileName, ExcludeCredentials: EXCLUDE_CREDENTIALS }, null, 2)}\n`);
  return file;
}

export function main(args = process.argv.slice(2), options = {}) {
  const dryRun = args.includes("--dry-run");
  const verifyOnly = args.includes("--verify-only");
  const receiptIndex = args.indexOf("--receipt");
  const receiptPath = receiptIndex >= 0 ? args[receiptIndex + 1] : null;
  const files = args
    .filter((arg, index) => arg !== "--dry-run" && arg !== "--verify-only" && arg !== "--receipt" && (receiptIndex < 0 || index !== receiptIndex + 1))
    .map((arg) => path.resolve(arg));
  try {
    if (!files.length) fail("usage: node sign-windows.mjs [--dry-run|--verify-only] <file>...");
    if (receiptIndex >= 0 && !receiptPath) fail("--receipt requires a path");
    if (dryRun) {
      console.log(`dry-run: ${verifyOnly ? "Authenticode verification" : "Azure Artifact Signing"} ${files.join(", ")}`);
      return 0;
    }
    const ctx = windowsSigningContext(options);
    if (verifyOnly) verifyWindowsFiles(files, { ctx });
    else signWindowsFiles(files, { ctx, receiptPath });
    return 0;
  } catch (error) {
    if (!(error instanceof WindowsSigningError)) throw error;
    if (!error.silent) console.error(`right-sign-windows: ${error.message}`);
    return error.exitCode;
  }
}

if (invokedDirectly(import.meta.url)) process.exit(main());

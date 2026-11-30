import crypto from "node:crypto";
import nodeFs from "node:fs";
import path from "node:path";
import { execFileSync as nodeExecFileSync, spawnSync as nodeSpawnSync } from "./background-process.mjs";
import { signMacosEntries } from "./mac-sign-core.mjs";
import { resolveMacosDeveloperIdIdentity } from "./macos-signing-identity.mjs";
import { runMacCodesignCommands } from "./macos-signing-session.mjs";

export const SWAP_HELPER_PACKAGE = "@rightkit/release";
export const SWAP_HELPER_BIN = ["bin", "darwin", "rightkit-swap"];
export const SWAP_HELPER_RECEIPT = ["bin", "darwin", "rightkit-swap.sign.json"];
export const SWAP_HELPER_MANIFEST = "crates/rightkit-fs/Cargo.toml";
export const SWAP_HELPER_CARGO_ARGS = ["build", "--manifest-path", SWAP_HELPER_MANIFEST, "--release", "-p", "rightkit-fs", "--features", "fs", "--bin", "rightkit-swap"];
export const SWAP_HELPER_METADATA_ARGS = ["metadata", "--format-version", "1", "--no-deps", "--manifest-path", SWAP_HELPER_MANIFEST];

export class SwapHelperError extends Error {
  constructor(code, message) { super(message); this.name = "SwapHelperError"; this.code = code; }
}

const helperPath = (packageDir) => path.join(packageDir, ...SWAP_HELPER_BIN);
const receiptPath = (packageDir) => path.join(packageDir, ...SWAP_HELPER_RECEIPT);
const sha256 = (fs, file) => crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");
export function committedSwapHelperDigest(packageDir, fs = nodeFs) {
  try { const m = /^([0-9a-f]{64})\s+\*?rightkit-swap\s*$/m.exec(fs.readFileSync(path.join(packageDir, "bin", "darwin", "rightkit-swap.sha256"), "utf8")); return m ? m[1] : null; }
  catch { return null; }
}
const tail = (text, lines = 30) => String(text ?? "").split(/\r?\n/).slice(-lines).join("\n");

export function isSwapHelperSigned(file, { execFileSync = nodeExecFileSync } = {}) {
  try { execFileSync("codesign", ["--verify", "--strict", file], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }); return true; }
  catch { return false; }
}

export function prepareSwapHelper({
  workspaceRoot, packageDir = path.join(workspaceRoot, "packages", "release"), platform = process.platform, run, env = process.env, fs = nodeFs,
  resolveIdentity = resolveMacosDeveloperIdIdentity,
  signOne = (codesignArgs) => runMacCodesignCommands([codesignArgs])[0],
  inspect = (cmd, args) => {
    const result = nodeSpawnSync(cmd, args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
    const output = `${result.stdout ?? ""}\n${result.stderr ?? ""}`;
    if (result.error || result.status !== 0) throw new Error(`${cmd} ${args.join(" ")} failed: ${output.trim() || result.error?.message}`);
    return output;
  },
  log = () => {},
}) {
  const dest = helperPath(packageDir);
  if (platform !== "darwin") {
    const committed = committedSwapHelperDigest(packageDir, fs);
    if (committed && fs.existsSync(dest) && sha256(fs, dest) === committed) return { file: dest, signed: true, built: false, identity: null };
    let receipt = null;
    try { receipt = JSON.parse(fs.readFileSync(receiptPath(packageDir), "utf8")); } catch {  }
    if (!fs.existsSync(dest) || receipt?.schema !== 1 || receipt.sha256 !== sha256(fs, dest)) {
      throw new SwapHelperError("SWAP_HELPER_MISSING", `${SWAP_HELPER_PACKAGE} must ship a signed ${SWAP_HELPER_BIN.join("/")}; it is absent or unsigned here (${platform}). Run \`right-release publish npm --package ${SWAP_HELPER_PACKAGE} --local\` on the Mac, where the Developer ID identity lives.`);
    }
    return { file: dest, signed: true, built: false, identity: receipt.identity ?? null };
  }
  const fail = (code, message) => { throw new SwapHelperError(code, message); };
  const committedDigest = committedSwapHelperDigest(packageDir, fs);
  if (committedDigest && fs.existsSync(dest) && sha256(fs, dest) === committedDigest) {
    if (!isSwapHelperSigned(dest)) fail("SWAP_HELPER_UNSIGNED", `the committed ${SWAP_HELPER_BIN.join("/")} matches its sha256 but its code signature does not verify`);
    log(`[right-release] using the committed signed ${SWAP_HELPER_BIN.join("/")} (sha256 ${committedDigest})`);
    return { file: dest, signed: true, built: false, identity: null };
  }
  const built = run("cargo", SWAP_HELPER_CARGO_ARGS, { cwd: workspaceRoot, env });
  if (built.error || built.status !== 0) fail("SWAP_HELPER_BUILD_FAILED", `rustright cargo ${SWAP_HELPER_CARGO_ARGS.join(" ")} failed (${built.error?.message ?? `exit ${built.status}`})\n${tail(`${built.stdout ?? ""}\n${built.stderr ?? ""}`)}`);
  const meta = run("cargo", SWAP_HELPER_METADATA_ARGS, { cwd: workspaceRoot, env });
  let targetDir;
  try { targetDir = JSON.parse(meta.stdout).target_directory; } catch {  }
  if (meta.status !== 0 || typeof targetDir !== "string" || !path.isAbsolute(targetDir)) fail("SWAP_HELPER_BUILD_FAILED", "cannot read the Cargo target directory to find rightkit-swap");
  const triple = `${process.arch === "arm64" ? "aarch64" : "x86_64"}-apple-darwin`;
  const candidates = [path.join(targetDir, triple, "release", "rightkit-swap"), path.join(targetDir, "release", "rightkit-swap")];
  const built_ = candidates.find((file) => fs.existsSync(file));
  if (!built_) fail("SWAP_HELPER_BUILD_FAILED", `the build did not produce rightkit-swap (looked in ${candidates.join(", ")})`);
  fs.mkdirSync(path.dirname(dest), { recursive: true });
  fs.rmSync(dest, { force: true });
  fs.copyFileSync(built_, dest);
  fs.chmodSync(dest, 0o755);
  let identity; let records;
  try {
    identity = resolveIdentity({ env });
    records = signMacosEntries([{ file: dest, options: [], hardenedRuntime: true }], { identity, signOne, inspect });
  } catch (error) {
    fs.rmSync(dest, { force: true });
    fail("SWAP_HELPER_SIGN_FAILED", `cannot Developer-ID sign ${SWAP_HELPER_BIN.join("/")}: ${error.message}`);
  }
  fs.writeFileSync(receiptPath(packageDir), `${JSON.stringify({ schema: 1, sha256: sha256(fs, dest), identity, codesign: records[0]?.codesign ?? "strict-valid" }, null, 2)}\n`);
  log(`[right-release] signed ${SWAP_HELPER_BIN.join("/")} with ${identity}`);
  return { file: dest, signed: true, built: true, identity };
}

/**
 * Runtime guard (install-app, macOS). A shipped helper that exists must be signed; an unsigned one is a typed error.
 * A helper that is absent is NOT an error here: install-app keeps its documented journaled two-rename fallback and
 * emits `swap-fallback` / `replaced {swap}` so the mode that ran is always logged.
 * @returns {{ present: boolean, file: string|null }}
 */
export function assertShippedSwapHelperSigned({ file, fs = nodeFs, execFileSync = nodeExecFileSync } = {}) {
  if (!file || !fs.existsSync(file)) return { present: false, file: file ?? null };
  if (!isSwapHelperSigned(file, { execFileSync })) {
    throw new SwapHelperError("SWAP_HELPER_UNSIGNED", `${file} is not validly code-signed, so the atomic swap helper cannot be trusted. Reinstall @rightkit/release from a build published with \`right-release publish npm --package ${SWAP_HELPER_PACKAGE} --local\` on the Mac (Developer ID signed), or set RIGHTKIT_SWAP to a signed helper.`);
  }
  return { present: true, file };
}

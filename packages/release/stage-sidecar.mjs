import { createHash } from "node:crypto";
import { checkRuntimeBundleOutput, checkRuntimeBundlePath, planRuntimeBundle, runtimeBundleRelative } from "./runtime-bundle-stage.mjs";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync as nodeSpawnSync } from "./background-process.mjs";
import { resolveCommand } from "./command-resolve.mjs";
import { ffmpegConfigurationProblem, ffmpegEncoderProblem } from "./ffmpeg-license.mjs";
import { carriedCargoMapOf } from "./stage-seam.mjs";
import { BUILD_LAUNCH_REFUSED, buildLaunch } from "./build-launch.mjs";
import { directCargoPath, directHost, managedHost, nonCompilingCargoEnv, runCargoSync } from "./managed-cargo.mjs";
import { snapshotCargoMetadata } from "./gate-serve.mjs";
import { snapshotRoot } from "./snapshot.mjs";
import { awaitStartBarrier, startBarrierOf } from "./start-barrier.mjs";

function sidecarCargoMetadata(cwd, args, env) {
  const cargoEnv = nonCompilingCargoEnv(env);
  const pathKey = process.platform === "win32" ? (Object.keys(cargoEnv).find((k) => k.toUpperCase() === "PATH") ?? "Path") : "PATH";
  const cargo = directCargoPath({ env: { ...cargoEnv, PATH: cargoEnv[pathKey] }, platform: process.platform }).cargo;
  let root = null; try { root = snapshotRoot({ env }); } catch { root = null; }
  return snapshotCargoMetadata({ cwd, args, cargo, env: cargoEnv, snapshotRootDir: root ?? "/nonexistent" });
}
import { APPROVAL_MACHO_STRIP_LINKEDIT_V1, APPROVAL_RAW_SHA256, approvalDigest } from "./macho-approval-hash.mjs";
import {
  bundledFileName, planMediaSidecar, sourceOfferText, stagedFileName, validateMediaSidecarConfig, verifyStagedSidecars, writeMediaSidecarNotices,
} from "./media-sidecar.mjs";
import { ContentDigestError, contentIdentity, digestFor } from "./content-digest.mjs";
import { oneOutput } from "./cross-targets.mjs";

export { readVerifiedStageReceipt, assertStageReceiptGuard } from "./stage-receipt.mjs";
export const STAGE_SIDECAR_CONTRACT = "rightkit-stage-sidecar-v1";
export const STAGE_SIDECAR_RECEIPT_NAME = "stage-sidecar.json";
export const DEFAULT_STAGE_DIR = "src-tauri/binaries";
export const DEFAULT_ORT_RESOURCE_DIR = "src-tauri/resources/runtime";

export class StageSidecarError extends Error {
  constructor(code, message, details = {}) {
    super(message, details.cause ? { cause: details.cause } : undefined);
    this.name = "StageSidecarError";
    this.code = code;
    const { cause: _cause, ...rest } = details;
    this.details = rest;
  }
}

const fail = (code, message, details) => { throw new StageSidecarError(code, message, details); };
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const SHA256 = /^[0-9a-f]{64}$/;
const KINDS = new Set(["cargo-bin", "ffmpeg", "onnxruntime", "native-library", "resource", "command", "remote", "cmake", "prebuilt", "runtime-manifest"]);
export const NESTED_BROKER_CODE = "STAGE_SIDECAR_NESTED_BROKER";
export const REMOTE_CACHE_DIR = ".right-release/cache/remote";
export const SLICE_ROOT = ".right-release/slices";
export const CMAKE_ROOT = ".right-release/cmake";
const UNIVERSAL = "universal-apple-darwin";
const SLICES = Object.freeze(["aarch64-apple-darwin", "x86_64-apple-darwin"]);
const MODES = new Set(["dev", "release"]);
const PROFILE = /^[a-z][a-z0-9_-]*$/;
const PLATFORMS = new Set(["mac", "win", "linux"]);
const NAME = /^[A-Za-z0-9][A-Za-z0-9_.-]*$/;
const MEMBER_SEGMENT = /^[A-Za-z0-9_.+@~-]+$/;

export function normalizeArchiveMember(member) {
  if (typeof member !== "string" || !member) return { error: "must be a non-empty string" };
  if (member.includes("\\")) return { error: "must not contain a backslash" };
  const value = member.startsWith("./") ? member.slice(2) : member;
  if (value.startsWith("/")) return { error: "must not be an absolute path" };
  if (/^[A-Za-z]:/.test(value)) return { error: "must not start with a drive prefix" };
  const segments = value.split("/");
  if (segments.some((segment) => segment === "")) return { error: "must not contain an empty segment" };
  if (segments.some((segment) => segment === "." || segment === "..")) return { error: "must not contain a '.' or '..' segment" };
  if (segments.length > 1 && !segments.every((segment) => MEMBER_SEGMENT.test(segment))) return { error: "has a segment with characters outside A-Z a-z 0-9 _ . + @ ~ -" };
  return { value, byPath: segments.length > 1 };
}
const NATIVE_LIBRARIES = Object.freeze(["onnxruntime", "directml", "pdfium", "whisper-cpp", "ggml", "sherpa-onnx"]);
const STATIC_CRATE_ROUTE = "is a static crate: depend on it through Cargo (its catalog row pins the crate checksum); there is no file to stage";
const NATIVE_OTHER_ROUTE = Object.freeze({ ffmpeg: "has its own kind: use { kind: \"ffmpeg\", ... }", "sqlite-vec": STATIC_CRATE_ROUTE, libgit2: STATIC_CRATE_ROUTE });
const NATIVE_VERSION = /^[A-Za-z0-9][A-Za-z0-9._+/-]{0,63}$/;
const KEYS = Object.freeze({
  "runtime-manifest": ["kind", "dir", "onnxruntime", "platforms"],
  "cargo-bin": ["kind", "package", "bin", "name", "profile", "features", "devFeatures", "manifestPath", "sha256", "dest", "clean", "platforms", "unifyFeatures"],
  ffmpeg: ["kind", "variant", "variants", "tools", "notices", "catalog", "stage", "bundleDir", "resourceDir", "sources", "probe", "platforms"],
  onnxruntime: ["kind", "version", "catalog", "resourceDir", "as", "licenseDir", "cacheDir", "companions", "platforms"],
  "native-library": ["kind", "library", "version", "catalog", "resourceDir", "licenseDir", "cacheDir", "as", "files", "companions", "source", "platforms"],
  resource: ["kind", "from", "to", "sha256", "machO", "clean", "platforms"],
  command: ["kind", "name", "cmd", "args", "cwd", "output", "externalBin", "dest", "sha256", "clean", "platforms"],
  remote: ["kind", "name", "url", "sha256", "latest", "dest", "to", "size", "extract", "extractTree", "extractKind", "memberSha256", "keptByMember", "executable", "clean", "platforms"],
  cmake: ["kind", "name", "repo", "commit", "target", "output", "cmakeArgs", "platformArgs", "generator", "platformGenerators", "architecture", "cmakeBin", "smoke", "sha256", "dest", "clean", "platforms"],
  prebuilt: ["kind", "name", "from", "manifest", "dest", "platforms"],
});
const TRIPLES = Object.freeze({
  "aarch64-apple-darwin": { platform: "mac", os: "macos", arch: "aarch64" },
  "x86_64-apple-darwin": { platform: "mac", os: "macos", arch: "x86_64" },
  "x86_64-pc-windows-msvc": { platform: "win", os: "windows", arch: "x86_64" },
  "aarch64-pc-windows-msvc": { platform: "win", os: "windows", arch: "aarch64" },
  "x86_64-unknown-linux-gnu": { platform: "linux", os: "linux", arch: "x86_64" },
  "aarch64-unknown-linux-gnu": { platform: "linux", os: "linux", arch: "aarch64" },
});

export function parseTargetTriple(target) {
  if (target === UNIVERSAL) return { triple: UNIVERSAL, platform: "mac", os: "macos", arch: "universal" };
  const row = typeof target === "string" ? TRIPLES[target] : undefined;
  if (!row) fail("STAGE_SIDECAR_TARGET_UNSUPPORTED", `unsupported target triple ${JSON.stringify(target)} (${Object.keys(TRIPLES).join(", ")})`);
  return { triple: target, ...row };
}

export function resolveTargetTriple({ target, env = process.env, run = defaultRun, cwd = process.cwd() } = {}) {
  if (target) return target;
  if (env.TAURI_ENV_TARGET_TRIPLE) return env.TAURI_ENV_TARGET_TRIPLE;
  const result = run("rustright", ["rustc", "-vV"], { cwd, env });
  const host = result?.stdout?.match(/^host:\s*(.+)$/m)?.[1]?.trim();
  if (!host || result.status !== 0) fail("STAGE_SIDECAR_TARGET_UNKNOWN", "cannot determine the host triple (rustright rustc -vV failed); pass a target");
  return host;
}

function relativePath(value, label, errors, { allowRoot = false } = {}) {
  if (typeof value !== "string" || !value.trim()) { errors.push(`${label} must be a non-empty relative path`); return undefined; }
  const normalized = value.replaceAll("\\", "/");
  if (path.isAbsolute(value) || /^[A-Za-z]:/.test(value) || normalized.split("/").includes("..")) { errors.push(`${label} must be relative and stay inside the app: ${value}`); return undefined; }
  if (!normalized.split("/").some((segment) => segment !== "" && segment !== ".")) {
    if (allowRoot) return ".";
    errors.push(`${label} must name a path inside the app (at least one normal segment), not the app root: ${value}`);
    return undefined;
  }
  return normalized.replace(/\/+$/, "");
}

function manifestPathOf(value, label, errors) {
  if (typeof value === "string" && !path.isAbsolute(value) && !/^[A-Za-z]:/.test(value) && value.replaceAll("\\", "/").split("/").includes("..")) {
    const normalized = path.posix.normalize(value.replaceAll("\\", "/"));
    if (!/(^|\/)Cargo\.toml$/.test(normalized)) { errors.push(`${label} must name a Cargo.toml when it leaves the app: ${value}`); return undefined; }
    return normalized;
  }
  return relativePath(value, label, errors);
}

function repositoryRootOf(fs, start) {
  for (let current = path.resolve(start); ; current = path.dirname(current)) {
    if (fs.existsSync(path.join(current, ".git"))) return current;
    if (path.dirname(current) === current) return undefined;
  }
}

function manifestFileOf(ctx, entry) {
  if (!entry.manifestPath) return undefined;
  const file = path.resolve(ctx.appRoot, entry.manifestPath);
  if (!entry.manifestPath.split("/").includes("..")) return file;
  const { fs } = ctx;
  const root = repositoryRootOf(fs, ctx.appRoot) ?? (ctx.cacheRoot ? repositoryRootOf(fs, ctx.cacheRoot) : undefined);
  if (!root) fail("STAGE_SIDECAR_CONFIG_INVALID", `cargo-bin ${entry.package}: manifestPath ${entry.manifestPath} leaves the app, and no repository root (.git) was found above ${ctx.appRoot} to bound it`, { package: entry.package });
  if (!fs.existsSync(file)) fail("STAGE_SIDECAR_CONFIG_INVALID", `cargo-bin ${entry.package}: manifestPath ${entry.manifestPath} does not exist (${file})`, { package: entry.package });
  const real = (value) => (typeof fs.realpathSync === "function" ? fs.realpathSync(value) : value);
  const inside = path.relative(real(root), real(file));
  if (inside === "" || inside === ".." || inside.startsWith(`..${path.sep}`) || path.isAbsolute(inside)) fail("STAGE_SIDECAR_CONFIG_INVALID", `cargo-bin ${entry.package}: manifestPath ${entry.manifestPath} resolves outside the repository ${root}`, { package: entry.package });
  return file;
}

const canonicalOutput = (value) => String(value).replaceAll("\\", "/").split("/").filter((segment) => segment !== "" && segment !== ".").join("/").toLowerCase();
const findClaimClash = (claimed, key) => claimed.find((other) => other.key === key || other.key.startsWith(`${key}/`) || key.startsWith(`${other.key}/`));
const reaches = (output, protectedPath) => output === protectedPath || protectedPath.startsWith(`${output}/`);

function protectedOutputPaths({ stageDir, receiptPath, entries = [] }) {
  const cacheDirs = entries.filter((entry) => (entry.kind === "onnxruntime" || entry.kind === "native-library") && entry.cacheDir).map((entry) => entry.cacheDir);
  return [stageDir, receiptPath, ".right-release", REMOTE_CACHE_DIR, ".git", "src", "src-tauri", "node_modules", "package.json", ...cacheDirs].filter(Boolean).map(canonicalOutput);
}

const stagedName = (name, t) => (t.arch === "universal" ? `${name}-${UNIVERSAL}` : stagedFileName(name, t.os, t.arch));

const ffmpegOutput = (entry, stageDir, tool, t) => (entry.resourceDir ? `${entry.resourceDir}/${bundledFileName(tool, t.os)}` : `${stageDir}/${stagedName(tool, t)}`);

export function resolveBuildMode(env = process.env) {
  const value = env?.RIGHTKIT_BUILD_MODE;
  if (value === undefined || value === "") return "release";
  if (!MODES.has(value)) fail("STAGE_SIDECAR_CONFIG_INVALID", `RIGHTKIT_BUILD_MODE must be dev or release, got ${JSON.stringify(value)}`);
  return value;
}

function parseProfile(value, label, errors) {
  if (value !== "release") { errors.push(`${label} must be "release" (no other Cargo profile is allowed, GC-A15); omit it, release is the default`); return "release"; }
  if (typeof value === "string") {
    if (!PROFILE.test(value)) errors.push(`${label} must be a Cargo profile name`);
    return value;
  }
  if (!isObject(value)) { errors.push(`${label} must be a Cargo profile name or { dev, release }`); return undefined; }
  for (const key of Object.keys(value)) if (!MODES.has(key)) errors.push(`${label}: unknown key ${JSON.stringify(key)} (allowed: dev, release)`);
  for (const mode of MODES) if (typeof value[mode] !== "string" || !PROFILE.test(value[mode])) errors.push(`${label}.${mode} must be a Cargo profile name`);
  return { dev: value.dev, release: value.release };
}

const CATALOG_DEFAULT_FILE = Object.freeze({ ffmpeg: "catalog/artifacts.json", onnxruntime: "catalog/native-libraries.json", "native-library": "catalog/native-libraries.json" });

function parseCatalogSpec(value, label, errors, kind) {
  if (value === undefined) return undefined;
  if (typeof value === "string") {
    if (path.isAbsolute(value) || /^[A-Za-z]:[\\/]/.test(value)) return { via: "absolute", file: value };
    const file = relativePath(value, label, errors);
    return file ? { via: "path", file } : undefined;
  }
  if (!isObject(value)) { errors.push(`${label} must be a path, { crate }, or { npm }`); return undefined; }
  const keys = Object.keys(value);
  if ("crate" in value) {
    for (const key of keys) if (!["crate", "file", "manifest"].includes(key)) errors.push(`${label}: unknown key ${JSON.stringify(key)} for { crate, file?, manifest? }`);
    if (typeof value.crate !== "string" || !NAME.test(value.crate)) { errors.push(`${label}.crate must be a Cargo package name`); return undefined; }
    const file = relativePath(value.file ?? CATALOG_DEFAULT_FILE[kind] ?? "catalog.json", `${label}.file`, errors);
    // An app whose Cargo root is not beside its release config (MailRight: src-tauri/Cargo.toml) names it; the crate is found in that workspace's graph.
    let manifest;
    if (value.manifest !== undefined) {
      manifest = relativePath(value.manifest, `${label}.manifest`, errors);
      if (manifest && !/(^|\/)Cargo\.toml$/.test(manifest)) { errors.push(`${label}.manifest must name a Cargo.toml`); manifest = undefined; }
      if (!manifest) return undefined;
    }
    return file ? { via: "crate", crate: value.crate, file, ...(manifest ? { manifest } : {}) } : undefined;
  }
  if ("npm" in value) {
    for (const key of keys) if (key !== "npm") errors.push(`${label}: unknown key ${JSON.stringify(key)} for { npm }`);
    const match = typeof value.npm === "string" ? /^((?:@[a-z0-9][a-z0-9._-]*\/)?[a-z0-9][a-z0-9._-]*)\/(.+)$/.exec(value.npm) : null;
    if (!match) { errors.push(`${label}.npm must be "<package>/<file>" (scoped packages allowed)`); return undefined; }
    const file = relativePath(match[2], `${label}.npm file`, errors);
    return file ? { via: "npm", pkg: match[1], file } : undefined;
  }
  errors.push(`${label} must be a path, { crate }, or { npm }`);
  return undefined;
}

const CMAKE_GENERATOR = /^[A-Za-z0-9][A-Za-z0-9 .+-]{0,60}$/;
const CMAKE_ARCHITECTURE = /^[A-Za-z0-9][A-Za-z0-9_-]{0,31}$/;
const CMAKE_DEFINE = /^-D[A-Za-z0-9_]+(?::[A-Z]+)?=[^\s]*$/;
const SOURCE_ARCHES = ["aarch64", "x86_64"];

function parseArchiveSource(value, label, errors) {
  if (!isObject(value)) { errors.push(`${label} must be { url, sha256, member, size? }`); return undefined; }
  for (const key of Object.keys(value)) if (!["url", "sha256", "member", "size"].includes(key)) errors.push(`${label}: unknown key ${JSON.stringify(key)}`);
  if (typeof value.url !== "string" || !/^https:\/\/[^\s/]+\/\S*$/.test(value.url)) errors.push(`${label}.url must be an https:// URL (no other scheme is fetched)`);
  if (typeof value.sha256 !== "string" || !SHA256.test(value.sha256)) errors.push(`${label}.sha256 is required and must be a lowercase 64-hex SHA-256 of the archive`);
  if (typeof value.member !== "string" || !NAME.test(value.member)) errors.push(`${label}.member must be the bare file name of one archive member (for example ffmpeg or ffmpeg.exe)`);
  if (value.size !== undefined && (!Number.isSafeInteger(value.size) || value.size <= 0)) errors.push(`${label}.size must be a positive integer (bytes)`);
  return { url: value.url, sha256: value.sha256, member: value.member, ...(value.size ? { size: value.size } : {}) };
}

function parseLocalSource(value, label, errors) {
  for (const key of Object.keys(value)) if (!["path", "member"].includes(key)) errors.push(`${label}: unknown key ${JSON.stringify(key)} for a local { path, member? } source`);
  const raw = value.path;
  const normalized = typeof raw === "string" ? raw.replaceAll("\\", "/") : "";
  if (typeof raw !== "string" || !raw.trim() || path.isAbsolute(raw) || /^[A-Za-z]:/.test(raw) || /^[a-z][a-z0-9+.-]*:\/\//i.test(normalized)) { errors.push(`${label}.path must be a relative path (it may start with ../); a URL belongs in { url, sha256, member }`); return undefined; }
  if (!normalized.split("/").some((segment) => segment !== "" && segment !== "." && segment !== "..")) { errors.push(`${label}.path must name a file or directory, not the app root or a bare parent: ${raw}`); return undefined; }
  if (value.member !== undefined && (typeof value.member !== "string" || !NAME.test(value.member))) errors.push(`${label}.member must be the bare file name of the binary inside the directory`);
  return { path: normalized.replace(/\/+$/, ""), ...(typeof value.member === "string" ? { member: value.member } : {}) };
}

function parseSourceDir(raw, label, errors) {
  const normalized = typeof raw === "string" ? raw.replaceAll("\\", "/") : "";
  if (typeof raw !== "string" || !raw.trim()) { errors.push(`${label} must be a non-empty directory path (relative to the app root, or absolute)`); return undefined; }
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(normalized)) { errors.push(`${label} must be a directory path, not a URL (a source dir is never downloaded)`); return undefined; }
  if (path.isAbsolute(raw) || /^[A-Za-z]:[\\/]/.test(raw)) return raw;
  if (/^[A-Za-z]:/.test(raw) || !normalized.split("/").some((segment) => segment !== "" && segment !== "." && segment !== "..")) { errors.push(`${label} must name a directory (relative to the app root, or absolute), not the app root, a bare parent or a drive-relative path: ${raw}`); return undefined; }
  return normalized.replace(/\/+$/, "");
}

const parseFfmpegSource = (value, label, errors) => (isObject(value) && "path" in value ? parseLocalSource(value, label, errors) : parseArchiveSource(value, label, errors));

function parseFfmpegSources(raw, where, errors, { universal }) {
  if (raw === undefined) return undefined;
  if (!isObject(raw) || !Object.keys(raw).length) { errors.push(`${where}: sources must be an object mapping ffmpeg or ffprobe to an archive source`); return undefined; }
  const out = {};
  for (const [tool, value] of Object.entries(raw)) {
    const label = `${where}: sources.${tool}`;
    if (!["ffmpeg", "ffprobe"].includes(tool)) { errors.push(`${label}: not ffmpeg or ffprobe`); continue; }
    const perArch = isObject(value) && SOURCE_ARCHES.some((arch) => arch in value) && !("url" in value) && !("path" in value);
    if (universal && !perArch) { errors.push(`${label} needs { aarch64, x86_64 } sources for universal-apple-darwin (each slice is a thin file)`); continue; }
    if (perArch) {
      for (const key of Object.keys(value)) if (!SOURCE_ARCHES.includes(key)) errors.push(`${label}: unknown arch ${JSON.stringify(key)}`);
      out[tool] = Object.fromEntries(SOURCE_ARCHES.filter((arch) => arch in value).map((arch) => [arch, parseFfmpegSource(value[arch], `${label}.${arch}`, errors)]));
    } else out[tool] = parseFfmpegSource(value, label, errors);
  }
  return out;
}

function parsePrebuiltManifest(raw, where, errors) {
  if (!isObject(raw)) { errors.push(`${where}: manifest must be { file, entry, sha256?, approvalSha256?, approvalAlgorithm? }`); return undefined; }
  for (const key of Object.keys(raw)) if (!["file", "entry", "sha256", "approvalSha256", "approvalAlgorithm"].includes(key)) errors.push(`${where}: manifest: unknown key ${JSON.stringify(key)}`);
  const file = relativePath(raw.file, `${where}: manifest.file`, errors);
  if (typeof raw.entry !== "string" || !/^[A-Za-z0-9_{}.-]+$/.test(raw.entry) || raw.entry.split(".").some((part) => part === "")) errors.push(`${where}: manifest.entry must be a dot path such as binaries.{platform}`);
  for (const key of ["sha256", "approvalSha256", "approvalAlgorithm"]) if (raw[key] !== undefined && (typeof raw[key] !== "string" || !/^[A-Za-z0-9_-]+$/.test(raw[key]))) errors.push(`${where}: manifest.${key} must be a field name`);
  if (raw.approvalAlgorithm !== undefined && raw.approvalSha256 === undefined) errors.push(`${where}: manifest.approvalAlgorithm needs approvalSha256`);
  if (!file) return undefined;
  return { file, entry: raw.entry, sha256: raw.sha256 ?? "sha256", ...(raw.approvalSha256 ? { approvalSha256: raw.approvalSha256 } : {}), ...(raw.approvalAlgorithm ? { approvalAlgorithm: raw.approvalAlgorithm } : {}) };
}

export function validateSidecarManifest(raw, { target, mode = "release" } = {}) {
  const t = parseTargetTriple(target);
  const errors = [];
  if (!MODES.has(mode)) fail("STAGE_SIDECAR_CONFIG_INVALID", `build mode must be dev or release, got ${JSON.stringify(mode)}`);
  const wrapper = Array.isArray(raw) ? { sidecars: raw } : raw;
  if (!isObject(wrapper)) fail("STAGE_SIDECAR_CONFIG_INVALID", "sidecars must be an array (or { sidecars, stageDir?, receiptPath?, profiles? })");
  for (const key of Object.keys(wrapper)) if (!["sidecars", "stageDir", "receiptPath", "profiles", "wipeStageDir"].includes(key)) errors.push(`unknown key ${JSON.stringify(key)}`);
  if (wrapper.wipeStageDir !== undefined && typeof wrapper.wipeStageDir !== "boolean") errors.push("wipeStageDir must be a boolean");
  if (wrapper.profiles !== undefined) errors.push("profiles is not allowed: every sidecar builds the release profile (GC-A15); remove the key");
  const defaultProfile = undefined;
  if (!Array.isArray(wrapper.sidecars) || !wrapper.sidecars.length) errors.push("sidecars must be a non-empty array");
  const stageDir = relativePath(wrapper.stageDir ?? DEFAULT_STAGE_DIR, "stageDir", errors);
  const receiptPath = wrapper.receiptPath === undefined
    ? (stageDir ? `${stageDir}/${STAGE_SIDECAR_RECEIPT_NAME}` : undefined)
    : relativePath(wrapper.receiptPath, "receiptPath", errors);
  const entries = [];
  const claimed = [];
  const claim = (output, label) => {
    const key = canonicalOutput(output);
    const clash = findClaimClash(claimed, key);
    if (clash?.key === key) errors.push(`${label} writes ${output}, which ${clash.label} already writes`);
    else if (clash) errors.push(`${label} writes ${output}, which overlaps ${clash.output} that ${clash.label} writes (outputs may not be nested inside each other)`);
    else claimed.push({ key, output, label });
  };
  for (const [index, item] of (Array.isArray(wrapper.sidecars) ? wrapper.sidecars : []).entries()) {
    const label = `sidecars[${index}]`;
    if (!isObject(item) || !KINDS.has(item.kind)) { errors.push(`${label}.kind must be one of ${[...KINDS].join(", ")}`); continue; }
    const where = `${label} (${item.kind})`;
    for (const key of Object.keys(item)) if (!KEYS[item.kind].includes(key)) errors.push(`${where}: unknown key ${JSON.stringify(key)} (allowed: ${KEYS[item.kind].join(", ")})`);
    let platforms;
    if (item.platforms !== undefined) {
      if (!Array.isArray(item.platforms) || !item.platforms.length || item.platforms.some((p) => !PLATFORMS.has(p))) errors.push(`${where}: platforms must be a non-empty list drawn from ${[...PLATFORMS].join(", ")}`);
      else platforms = [...item.platforms];
    }
    const skipped = platforms ? !platforms.includes(t.platform) : false;
    const sha = (value, name) => {
      if (value !== undefined && !SHA256.test(value ?? "")) errors.push(`${where}: ${name} must be a lowercase 64-hex SHA-256`);
    };
    const entry = { kind: item.kind, index, skipped, ...(platforms ? { platforms } : {}) };
    const destOf = (value, field = "dest") => (value === undefined ? undefined : relativePath(value, `${where}: ${field}`, errors));
    const cleanOf = () => {
      if (item.clean !== undefined && typeof item.clean !== "boolean") errors.push(`${where}: clean must be a boolean`);
      return item.clean === true;
    };
    const stagedClaim = (name) => `${stageDir}/${stagedName(name, t)}`;
    if (item.kind === "runtime-manifest") {
      const dir = relativePath(item.dir, `${where}: dir`, errors);
      if (dir && !runtimeBundleRelative(dir)) errors.push(`${where}: dir contains a non-portable or reserved path component`);
      const identity = item.onnxruntime;
      if (!isObject(identity) || Object.keys(identity).some((key) => !["version", "variant", "catalogRow"].includes(key)) || [identity.version, identity.variant, identity.catalogRow].some((value) => typeof value !== "string" || !value || value.trim() !== value)) errors.push(`${where}: onnxruntime must be exactly { version, variant, catalogRow } with nonblank strings`);
      if (!skipped && dir) claim(`${dir}/manifest.json`, where);
      Object.assign(entry, { dir, onnxruntime: identity });
    } else if (item.kind === "cargo-bin") {
      if (typeof item.package !== "string" || !NAME.test(item.package)) errors.push(`${where}: package must be a Cargo package name`);
      const bin = item.bin ?? item.package;
      if (typeof bin !== "string" || !NAME.test(bin)) errors.push(`${where}: bin must be a binary target name`);
      const name = item.name ?? bin;
      if (typeof name !== "string" || !NAME.test(name) || /\.exe$/i.test(name) || name !== path.basename(name)) errors.push(`${where}: name must be a bare sidecar name (no path, no .exe, no target triple)`);
      const declared = item.profile !== undefined ? parseProfile(item.profile, `${where}: profile`, errors) : (defaultProfile ?? "release");
      const profile = isObject(declared) ? declared[mode] : declared;
      const devFeatures = item.devFeatures ?? [];
      const badList = (list) => !Array.isArray(list) || list.some((f) => typeof f !== "string" || !/^[A-Za-z0-9_/-]+$/.test(f));
      if (badList(item.features ?? [])) errors.push(`${where}: features must be a list of feature names (package/feature allowed)`);
      if (badList(devFeatures)) errors.push(`${where}: devFeatures must be a list of feature names (package/feature allowed)`);
      const features = [...(item.features ?? []), ...(mode === "dev" && Array.isArray(devFeatures) ? devFeatures : [])];
      const manifestPath = item.manifestPath === undefined ? undefined : manifestPathOf(item.manifestPath, `${where}: manifestPath`, errors);
      // NN09: `unifyFeatures: true` is the app's statement that this program may build in one cargo call with its compatible siblings
      // even where that call resolves its dependencies with more features than it would alone (Pulse run-pulse, t8).
      if (item.unifyFeatures !== undefined && item.unifyFeatures !== true) errors.push(`${where}: unifyFeatures, when given, must be true`);
      sha(item.sha256, "sha256");
      const dest = destOf(item.dest);
      const clean = cleanOf();
      if (!skipped) { if (dest) claim(dest, where); else if (typeof name === "string" && stageDir) claim(stagedClaim(name), where); }
      Object.assign(entry, { package: item.package, bin, name, profile, features: [...features], ...(item.unifyFeatures === true ? { unifyFeatures: true } : {}), ...(manifestPath ? { manifestPath } : {}), ...(item.sha256 ? { sha256: item.sha256 } : {}), ...(dest ? { dest } : {}), ...(clean ? { clean } : {}) });
    } else if (item.kind === "ffmpeg") {
      const { kind: _kind, platforms: _platforms, catalog: rawCatalog, sources: rawSources, probe: rawProbe, resourceDir: rawResourceDir, ...rest } = item;
      if (rest.stage !== undefined && isObject(rest.stage) && rest.stage.cmd === "cargo") errors.push(`${where}: stage.cmd must not be bare cargo; use { cmd: "rustright", args: ["cargo", ...] }`);
      if (rest.stage !== undefined && isObject(rest.stage) && rest.stage.cmd === "rightkit") errors.push(`${where}: stage.cmd "rightkit" is the retired name of the RustRight client (rustright#91); use { cmd: "rustright", args: ["cargo", ...] }`);
      const catalogSpec = parseCatalogSpec(rawCatalog, `${where}: catalog`, errors, "ffmpeg");
      if (catalogSpec) entry.catalogSpec = catalogSpec;
      if (rawProbe !== undefined && typeof rawProbe !== "boolean" && !isObject(rawProbe)) errors.push(`${where}: probe must be a boolean or a probe policy`);
      if (rawProbe === true) entry.probe = true;
      if (isObject(rawProbe)) {
        const policy = {};
        for (const key of Object.keys(rawProbe)) if (!["filters", "encoders", "forbidConfigureFlags"].includes(key)) errors.push(`${where}: probe has unknown key ${JSON.stringify(key)}`);
        for (const key of ["filters", "encoders", "forbidConfigureFlags"]) {
          if (rawProbe[key] === undefined) continue;
          const list = rawProbe[key];
          const pattern = key === "forbidConfigureFlags" ? /^--[a-z0-9][a-z0-9-]*$/ : /^[A-Za-z0-9_]+$/;
          if (!Array.isArray(list) || list.some((value) => typeof value !== "string" || !pattern.test(value)) || new Set(list).size !== list.length) errors.push(`${where}: probe.${key} must contain unique, valid names`);
          else policy[key] = [...list];
        }
        if (["filters", "encoders", "forbidConfigureFlags"].some((key) => policy[key]?.length) && Array.isArray(item.tools) && !item.tools.includes("ffmpeg")) errors.push(`${where}: probe capability and forbidden-flag checks require ffmpeg in tools`);
        entry.probe = policy;
      }
      const sources = parseFfmpegSources(rawSources, where, errors, { universal: !skipped && t.arch === "universal" });
      if (sources) entry.sources = sources;
      const resourceDir = rawResourceDir === undefined ? undefined : relativePath(rawResourceDir, `${where}: resourceDir`, errors);
      if (rawResourceDir !== undefined && item.bundleDir !== undefined) errors.push(`${where}: bundleDir and resourceDir cannot be combined: bundleDir places an externalBin in the app bundle, resourceDir stages flat files (drop bundleDir)`);
      if (resourceDir) entry.resourceDir = resourceDir;
      if (!skipped) {
        const mediaErrors = (error) => errors.push(...String(error.message).split("\n").filter((line) => line.startsWith("- ")).map((line) => `${where}: ${line.slice(2)}`).concat(error.message.startsWith("invalid") ? [] : [`${where}: ${error.message}`]));
        if (t.arch === "universal") {
          try {
            entry.slices = SLICES.map((triple) => {
              const slice = parseTargetTriple(triple);
              return { triple, arch: slice.arch, media: validateMediaSidecarConfig({ ...rest, arch: slice.arch, stageDir: `${SLICE_ROOT}/${triple}` }, { platform: t.platform, hostArch: slice.arch }) };
            });
            entry.media = entry.slices[0].media;
            for (const tool of entry.media.tools) claim(ffmpegOutput(entry, stageDir, tool, t), where);
          } catch (error) { mediaErrors(error); }
        } else {
          try {
            const config = validateMediaSidecarConfig({ ...rest, arch: t.arch, stageDir }, { platform: t.platform, hostArch: t.arch });
            for (const tool of config.tools) claim(ffmpegOutput(entry, stageDir, tool, t), where);
            entry.media = config;
          } catch (error) { mediaErrors(error); }
        }
      }
    } else if (item.kind === "onnxruntime" || item.kind === "native-library") {
      const native = item.kind === "native-library";
      const library = native ? item.library : "onnxruntime";
      if (native) {
        if (typeof library !== "string" || !library) errors.push(`${where}: library is required (one of ${NATIVE_LIBRARIES.join(", ")})`);
        else if (Object.hasOwn(NATIVE_OTHER_ROUTE, library)) errors.push(`${where}: library ${library} ${NATIVE_OTHER_ROUTE[library]}`);
        else if (!NATIVE_LIBRARIES.includes(library)) errors.push(`${where}: unknown library ${JSON.stringify(library)} (one of ${NATIVE_LIBRARIES.join(", ")})`);
        if (typeof item.version !== "string" || !NATIVE_VERSION.test(item.version)) errors.push(`${where}: version must be a catalog version token (letters, digits and . _ + / -), such as 1.24.4 or chromium/8021`);
      } else if (typeof item.version !== "string" || !/^\d+\.\d+\.\d+$/.test(item.version)) errors.push(`${where}: version must be x.y.z`);
      const resourceDir = relativePath(item.resourceDir ?? DEFAULT_ORT_RESOURCE_DIR, `${where}: resourceDir`, errors);
      const licenseDir = relativePath(item.licenseDir ?? (resourceDir ? `${resourceDir}/LICENSES` : "x"), `${where}: licenseDir`, errors);
      const cacheDir = relativePath(item.cacheDir ?? (native ? ".cache/native-library" : ".cache/onnxruntime"), `${where}: cacheDir`, errors);
      const catalogSpec = parseCatalogSpec(item.catalog, `${where}: catalog`, errors, item.kind);
      if (item.as !== undefined && (typeof item.as !== "string" || !NAME.test(item.as))) errors.push(`${where}: as must be a bare file name`);
      if (item.companions !== undefined && typeof item.companions !== "boolean") errors.push(`${where}: companions must be a boolean`);
      let files;
      let source;
      if (native) {
        if (item.files !== undefined) {
          if (!Array.isArray(item.files) || !item.files.length || item.files.some((file) => typeof file !== "string" || !NAME.test(file))) errors.push(`${where}: files must be a non-empty list of bare file names (catalog artifactFileName values)`);
          else if (new Set(item.files).size !== item.files.length) errors.push(`${where}: files names a file twice`);
          else files = [...item.files];
          if (item.as !== undefined && Array.isArray(item.files) && item.files.length !== 1) errors.push(`${where}: as renames one file, so files must list exactly one (it lists ${item.files.length})`);
        }
        if (item.source !== undefined) {
          if (!isObject(item.source)) errors.push(`${where}: source must be { dir }`);
          else {
            for (const key of Object.keys(item.source)) if (key !== "dir") errors.push(`${where}: source: unknown key ${JSON.stringify(key)} (allowed: dir)`);
            source = parseSourceDir(item.source.dir, `${where}: source.dir`, errors);
            if (source) source = { dir: source };
          }
        }
        if (!skipped && resourceDir) for (const name of typeof item.as === "string" ? [item.as] : (files ?? [])) claim(`${resourceDir}/${name}`, where);
      }
      Object.assign(entry, { library, version: item.version, resourceDir, licenseDir, cacheDir, companions: item.companions !== false, ...(catalogSpec ? { catalogSpec } : {}), ...(item.as ? { as: item.as } : {}), ...(files ? { files } : {}), ...(source ? { source } : {}) });
    } else if (item.kind === "command") {
      const name = item.name;
      if (typeof name !== "string" || !NAME.test(name) || /\.exe$/i.test(name) || name !== path.basename(name)) errors.push(`${where}: name must be a bare sidecar name (no path, no .exe, no target triple)`);
      if (typeof item.cmd !== "string" || !item.cmd.trim() || /\s/.test(item.cmd)) errors.push(`${where}: cmd must be one executable name or path with no spaces (arguments go in args; no shell is used)`);
      const args = item.args ?? [];
      if (!Array.isArray(args) || args.some((a) => typeof a !== "string")) errors.push(`${where}: args must be a list of strings`);
      const cwd = item.cwd === undefined ? undefined : relativePath(item.cwd, `${where}: cwd`, errors, { allowRoot: true });
      const output = relativePath(item.output, `${where}: output`, errors);
      const dest = destOf(item.dest);
      const clean = cleanOf();
      sha(item.sha256, "sha256");
      if (dest) { if (item.externalBin === true) errors.push(`${where}: externalBin must be false or omitted with dest (a dest file is not staged as <name>-<triple>)`); }
      else if (item.externalBin !== true) errors.push(`${where}: externalBin must be true (the output is staged as <name>-<triple>)`);
      if (!skipped) { if (dest) claim(dest, where); else if (typeof name === "string" && stageDir) claim(stagedClaim(name), where); }
      Object.assign(entry, { name, cmd: item.cmd, args: Array.isArray(args) ? [...args] : [], ...(cwd ? { cwd } : {}), output, ...(item.sha256 ? { sha256: item.sha256 } : {}), ...(dest ? { dest } : {}), ...(clean ? { clean } : {}) });
    } else if (item.kind === "remote") {
      const name = item.name;
      if (typeof name !== "string" || !NAME.test(name)) errors.push(`${where}: name must be a bare label`);
      if (typeof item.url !== "string" || !/^https:\/\/[^\s/]+\/\S*$/.test(item.url)) errors.push(`${where}: url must be an https:// URL (no other scheme is fetched)`);
      let latest;
      if (item.latest !== undefined) {
        if (item.sha256 !== undefined) errors.push(`${where}: give sha256 or latest, not both`);
        if (!isObject(item.latest)) errors.push(`${where}: latest must be { checksums, file? }`);
        else {
          for (const key of Object.keys(item.latest)) if (!["checksums", "file"].includes(key)) errors.push(`${where}: latest: unknown key ${JSON.stringify(key)} (allowed: checksums, file)`);
          if (typeof item.latest.checksums !== "string" || !/^https:\/\/[^\s/]+\/\S*$/.test(item.latest.checksums)) errors.push(`${where}: latest.checksums must be an https:// URL of the publisher's SHA-256 list`);
          if (item.latest.file !== undefined && (typeof item.latest.file !== "string" || !item.latest.file || /[\\/\s]/.test(item.latest.file))) errors.push(`${where}: latest.file must be the bare file name listed in the checksum file (default: the last segment of url)`);
          if (item.extract !== undefined || item.extractKind !== undefined) errors.push(`${where}: latest cannot be combined with extract (an archive is pinned by sha256)`);
          if (mode !== "dev" && !skipped) errors.push(`${where}: latest is a dev-only policy (RIGHTKIT_BUILD_MODE=dev); a release build pins sha256 (the dev stage records the resolved digest in the receipt)`);
          latest = { checksums: item.latest.checksums, ...(item.latest.file ? { file: item.latest.file } : {}) };
        }
      } else if (typeof item.sha256 !== "string" || !SHA256.test(item.sha256)) errors.push(`${where}: sha256 is required (or latest, in a dev build) and must be a lowercase 64-hex SHA-256`);
      if (item.dest !== undefined && item.to !== undefined) errors.push(`${where}: give dest or to, not both`);
      if (item.dest === undefined && item.to === undefined) errors.push(`${where}: dest (or to) is required`);
      const dest = destOf(item.dest ?? item.to, item.dest === undefined ? "to" : "dest");
      if (item.size !== undefined && (!Number.isSafeInteger(item.size) || item.size <= 0)) errors.push(`${where}: size must be a positive integer (bytes)`);
      if (item.extract !== undefined) { const member = normalizeArchiveMember(item.extract); if (member.error || (!member.byPath && !NAME.test(member.value))) errors.push(`${where}: extract must be the bare file name of one archive member or its archive path (posix, no leading /, no .. segment): ${member.error ?? "invalid file name"}`); }
      let extractTree;
      if (item.extractTree !== undefined) {
        if (item.extract !== undefined || item.extractKind !== undefined || item.memberSha256 !== undefined || item.executable !== undefined) errors.push(`${where}: extractTree cannot be combined with extract, extractKind, memberSha256 or executable`);
        if (item.latest !== undefined) errors.push(`${where}: extractTree needs a pinned sha256, not latest`);
        if (item.extractTree === true || item.extractTree === ".") extractTree = ".";
        else if (typeof item.extractTree === "string") {
          const root = normalizeArchiveMember(item.extractTree.replace(/\/+$/, ""));
          if (root.error) errors.push(`${where}: extractTree must be true (the whole archive) or the directory inside the archive to stage (posix, no leading /, no .. segment): ${root.error}`);
          else extractTree = root.value;
        } else errors.push(`${where}: extractTree must be true or an archive directory path`);
        if (item.dest === undefined && item.to === undefined) errors.push(`${where}: extractTree needs dest (the directory the tree is staged into)`);
      }
      if (item.memberSha256 !== undefined && (item.extract === undefined || !SHA256.test(item.memberSha256 ?? ""))) errors.push(`${where}: memberSha256 must be a lowercase 64-hex SHA-256 and needs extract`);
      if (item.extractKind !== undefined && item.extractKind !== "nsis") errors.push(`${where}: extractKind must be "nsis" (omit it for tar-readable zip/tgz/nupkg archives)`);
      if (item.extractKind === "nsis") {
        if (item.extract === undefined) errors.push(`${where}: extractKind "nsis" needs extract (the installer member path, e.g. bin/smartctl.exe)`);
        if (typeof item.memberSha256 !== "string" || !SHA256.test(item.memberSha256)) errors.push(`${where}: extractKind "nsis" requires memberSha256 (the extracted member's lowercase 64-hex SHA-256); an NSIS member is never staged unpinned`);
      }
      if (item.keptByMember !== undefined && (typeof item.keptByMember !== "boolean" || item.memberSha256 === undefined || item.extractKind !== undefined)) errors.push(`${where}: keptByMember must be a boolean and needs extract with memberSha256, without extractKind`);
      if (item.executable !== undefined && typeof item.executable !== "boolean") errors.push(`${where}: executable must be a boolean`);
      const clean = cleanOf();
      if (dest && !skipped) claim(dest, where);
      Object.assign(entry, { name, url: item.url, ...(latest ? { latest } : { sha256: item.sha256 }), dest, ...(item.extractKind ? { extractKind: item.extractKind } : {}), ...(item.size ? { size: item.size } : {}), ...(item.extract ? { extract: item.extract } : {}), ...(extractTree ? { extractTree } : {}), ...(item.memberSha256 ? { memberSha256: item.memberSha256 } : {}), ...(item.keptByMember ? { keptByMember: true } : {}), ...(item.executable ? { executable: true } : {}), ...(clean ? { clean } : {}) });
    } else if (item.kind === "cmake") {
      const name = item.name;
      if (typeof name !== "string" || !NAME.test(name) || /\.exe$/i.test(name) || name !== path.basename(name)) errors.push(`${where}: name must be a bare sidecar name (no path, no .exe, no target triple)`);
      if (typeof item.repo !== "string" || !/^https:\/\/[^\s/]+\/\S*$/.test(item.repo)) errors.push(`${where}: repo must be an https:// URL (no other scheme is fetched)`);
      if (typeof item.commit !== "string" || !/^[0-9a-f]{40}$/.test(item.commit)) errors.push(`${where}: commit must be a full lowercase 40-hex commit id (a branch or tag is not a pin)`);
      const target = item.target ?? name;
      if (typeof target !== "string" || !NAME.test(target)) errors.push(`${where}: target must be a build target name`);
      let output;
      if (item.output !== undefined) output = relativePath(item.output, `${where}: output`, errors);
      const flagList = (value, label) => {
        if (value === undefined) return [];
        if (!Array.isArray(value) || value.some((arg) => typeof arg !== "string" || !CMAKE_DEFINE.test(arg))) { errors.push(`${where}: ${label} must be a list of -DNAME=value definitions (no shell, no other flags)`); return []; }
        return [...value];
      };
      const cmakeArgs = flagList(item.cmakeArgs, "cmakeArgs");
      const platformArgs = {};
      if (item.platformArgs !== undefined) {
        if (!isObject(item.platformArgs)) errors.push(`${where}: platformArgs must be an object keyed by mac, win or linux`);
        else for (const [key, list] of Object.entries(item.platformArgs)) {
          if (!PLATFORMS.has(key)) errors.push(`${where}: platformArgs.${key}: platforms are ${[...PLATFORMS].join(", ")}`);
          else platformArgs[key] = flagList(list, `platformArgs.${key}`);
        }
      }
      if (item.generator !== undefined && (typeof item.generator !== "string" || !CMAKE_GENERATOR.test(item.generator))) errors.push(`${where}: generator must be a generator name such as "Ninja"`);
      const platformGenerators = {};
      if (item.platformGenerators !== undefined) {
        if (!isObject(item.platformGenerators)) errors.push(`${where}: platformGenerators must be an object keyed by mac, win or linux`);
        else for (const [key, generator] of Object.entries(item.platformGenerators)) {
          if (!PLATFORMS.has(key)) errors.push(`${where}: platformGenerators.${key}: platforms are ${[...PLATFORMS].join(", ")}`);
          else if (typeof generator !== "string" || !CMAKE_GENERATOR.test(generator)) errors.push(`${where}: platformGenerators.${key} must be a generator name such as "Visual Studio 17 2022"`);
          else platformGenerators[key] = generator;
        }
      }
      if (item.architecture !== undefined && (typeof item.architecture !== "string" || !CMAKE_ARCHITECTURE.test(item.architecture))) errors.push(`${where}: architecture must be a cmake -A platform such as x64, Win32 or ARM64`);
      if (item.cmakeBin !== undefined && (typeof item.cmakeBin !== "string" || !item.cmakeBin.trim() || /[\0\r\n]/.test(item.cmakeBin))) errors.push(`${where}: cmakeBin must be a cmake executable name or path`);
      if (item.smoke !== undefined && (!Array.isArray(item.smoke) || item.smoke.some((arg) => typeof arg !== "string"))) errors.push(`${where}: smoke must be a list of argument strings`);
      sha(item.sha256, "sha256");
      const dest = destOf(item.dest);
      const clean = cleanOf();
      if (!skipped) { if (dest) claim(dest, where); else if (typeof name === "string" && stageDir) claim(stagedClaim(name), where); }
      Object.assign(entry, { name, repo: item.repo, commit: item.commit, target, ...(output ? { output } : {}), cmakeArgs, platformArgs, ...(item.generator ? { generator: item.generator } : {}), ...(Object.keys(platformGenerators).length ? { platformGenerators } : {}), ...(item.architecture ? { architecture: item.architecture } : {}), ...(item.cmakeBin ? { cmakeBin: item.cmakeBin.trim() } : {}), ...(item.smoke ? { smoke: [...item.smoke] } : {}), ...(item.sha256 ? { sha256: item.sha256 } : {}), ...(dest ? { dest } : {}), ...(clean ? { clean } : {}) });
    } else if (item.kind === "prebuilt") {
      const name = item.name;
      if (typeof name !== "string" || !NAME.test(name) || /\.exe$/i.test(name) || name !== path.basename(name)) errors.push(`${where}: name must be a bare sidecar name (no path, no .exe, no target triple)`);
      let from;
      if (isObject(item.from)) {
        from = {};
        for (const [arch, value] of Object.entries(item.from)) {
          if (!SOURCE_ARCHES.includes(arch)) errors.push(`${where}: from.${arch}: arches are ${SOURCE_ARCHES.join(", ")}`);
          else { const file = relativePath(value, `${where}: from.${arch}`, errors); if (file) from[arch] = file; }
        }
        if (!Object.keys(item.from).length) errors.push(`${where}: from must name at least one of ${SOURCE_ARCHES.join(", ")}`);
        if (!skipped && t.arch === "universal" && !SOURCE_ARCHES.every((arch) => arch in item.from)) errors.push(`${where}: from needs both aarch64 and x86_64 for universal-apple-darwin (or omit from to use the staged <name>-<slice triple> files)`);
      } else from = item.from === undefined ? undefined : relativePath(item.from, `${where}: from`, errors);
      const manifest = parsePrebuiltManifest(item.manifest, where, errors);
      if (!skipped && t.arch === "universal" && typeof item.from === "string") errors.push(`${where}: from must be { aarch64, x86_64 } for universal-apple-darwin (each slice is verified against its own manifest entry, then lipo-merged)`);
      const dest = destOf(item.dest);
      if (!skipped) { if (dest) claim(dest, where); else if (typeof name === "string" && stageDir) claim(stagedClaim(name), where); }
      Object.assign(entry, { name, ...(from ? { from } : {}), ...(manifest ? { manifest } : {}), ...(dest ? { dest } : {}) });
    } else {
      const from = relativePath(item.from, `${where}: from`, errors);
      const to = relativePath(item.to, `${where}: to`, errors);
      sha(item.sha256, "sha256");
      if (item.machO !== undefined && typeof item.machO !== "boolean") errors.push(`${where}: machO must be a boolean`);
      const clean = cleanOf();
      if (to && !skipped) claim(to, where);
      Object.assign(entry, { from, to, ...(clean ? { clean } : {}),...(item.sha256 ? { sha256: item.sha256 } : {}), ...(item.machO ? { machO: true } : {}) });
    }
    entries.push(entry);
  }
  for (const entry of entries.filter((item) => item.kind === "runtime-manifest" && !item.skipped)) {
    const dir = entry.dir && canonicalOutput(entry.dir);
    if (dir && [receiptPath, stageDir].filter(Boolean).some((output) => { const key = canonicalOutput(output); return key === dir || key.startsWith(`${dir}/`) || dir.startsWith(`${key}/`); })) errors.push(`sidecars[${entry.index}] (runtime-manifest) cannot overlap the stage directory or receipt`);
    if (entries.some((item) => !item.skipped && item.index > entry.index)) errors.push(`sidecars[${entry.index}] (runtime-manifest) must follow every active staging entry`);
    const producers = entries.filter((item) => !item.skipped && item.index < entry.index && (item.kind === "onnxruntime" || (item.kind === "native-library" && item.library === "onnxruntime")) && item.resourceDir === entry.dir);
    if (producers.length !== 1) errors.push(`sidecars[${entry.index}] (runtime-manifest) needs exactly one earlier ONNX producer in its directory`);
  }
  const protectedPaths = protectedOutputPaths({ stageDir, receiptPath, entries });
  for (const { key, output, label } of claimed) {
    const hit = protectedPaths.find((protectedPath) => reaches(key, protectedPath));
    if (hit) errors.push(`${label} writes ${output}, which is or contains ${hit}; stage-sidecar never overwrites or cleans the app's stage directory, receipt, cache, .git, src, src-tauri, node_modules or package.json`);
  }
  if (errors.length) fail("STAGE_SIDECAR_CONFIG_INVALID", `invalid sidecars configuration:\n${errors.map((line) => `- ${line}`).join("\n")}`, { errors });
  return { target: t, mode, stageDir, receiptPath, wipeStageDir: wrapper.wipeStageDir === true, entries, claims: claimed };
}

const sha256Of = (bytes) => createHash("sha256").update(bytes).digest("hex");
function catalogContentDigest(bytes, arch) {
  const identity = contentIdentity(bytes);
  return digestFor(identity, arch) ?? (identity.slices.length === 1 ? identity.slices[0].sha256 : null);
}
const profileDirectory = (profile) => (profile === "dev" || profile === "test" ? "debug" : profile === "bench" ? "release" : profile);
const tail = (text, lines = 12) => String(text ?? "").trim().split("\n").slice(-lines).join("\n");

export function defaultRun(command, args, { cwd, env = process.env } = {}) {
  if (command === "rightkit") throw new Error("`rightkit` is the retired name of the RustRight client (rustright#91); use rustright (stage: { cmd: \"rustright\" })");
  if (command === "rustright" && args[0] === "cargo") return runCargoSync(args.slice(1), { cwd, env, encoding: "utf8", maxBuffer: 512 * 1024 * 1024, shell: false, windowsHide: true, stdio: ["inherit", "pipe", "inherit"] });
  const launch = command === "rustright" ? resolveCommand(command, args, { root: cwd, env }) : { command, args };
  return nodeSpawnSync(launch.command, launch.args, {
    cwd, env: { ...env, ...(launch.env ?? {}) }, encoding: "utf8", maxBuffer: 512 * 1024 * 1024, shell: false, windowsHide: true, stdio: ["inherit", "pipe", "inherit"],
  });
}

const isDebugSymbolMember = (member) => member.split("/").some((part) => part.toLowerCase().endsWith(".dsym"));

export function archiveTar({ platform = process.platform, env = process.env } = {}) {
  return platform === "win32" ? path.win32.join(env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe") : "tar";
}

export function defaultExtractMember({ archive, fileName, destDir, run = defaultRun, tar = archiveTar() }) {
  const wanted = normalizeArchiveMember(fileName);
  if (wanted.error) fail("STAGE_SIDECAR_EXTRACT_FAILED", `archive member ${JSON.stringify(fileName)} ${wanted.error}`);
  const listing = run(tar, ["-tf", archive], { cwd: path.dirname(archive) });
  if (listing.status !== 0) fail("STAGE_SIDECAR_EXTRACT_FAILED", `cannot list ${archive}`);
  const lines = String(listing.stdout).split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
  const members = wanted.byPath
    ? lines.filter((line) => (line.startsWith("./") ? line.slice(2) : line) === wanted.value)
    : lines.filter((line) => path.posix.basename(line) === wanted.value && !isDebugSymbolMember(line));
  if (members.length !== 1) fail("STAGE_SIDECAR_EXTRACT_FAILED", `${archive} has ${members.length} members ${wanted.byPath ? "at the path" : "named"} ${wanted.value}, expected exactly one`);
  const extracted = run(tar, ["-xf", archive, "-C", destDir, members[0]], { cwd: path.dirname(archive) });
  if (extracted.status !== 0) fail("STAGE_SIDECAR_EXTRACT_FAILED", `cannot extract ${members[0]} from ${archive}`);
  const out = path.join(destDir, ...members[0].split("/"));
  const inside = path.relative(path.resolve(destDir), path.resolve(out));
  if (!inside || inside === ".." || inside.startsWith(`..${path.sep}`) || path.isAbsolute(inside)) fail("STAGE_SIDECAR_EXTRACT_FAILED", `member ${members[0]} of ${archive} resolves outside the extraction directory`);
  return out;
}

export function defaultExtractTree({ archive, root = ".", destDir, run = defaultRun, tar = archiveTar() }) {
  const listing = run(tar, ["-tf", archive], { cwd: path.dirname(archive) });
  if (listing.status !== 0) fail("STAGE_SIDECAR_EXTRACT_FAILED", `cannot list ${archive}`);
  const lines = String(listing.stdout).split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
  if (!lines.length) fail("STAGE_SIDECAR_EXTRACT_FAILED", `${archive} is empty`);
  for (const line of lines) {
    const member = line.startsWith("./") ? line.slice(2) : line;
    if (member.startsWith("/") || /^[A-Za-z]:/.test(member) || member.includes("\\") || member.split("/").includes("..")) fail("STAGE_SIDECAR_EXTRACT_FAILED", `${archive} has an unsafe member ${JSON.stringify(line)}; nothing staged`);
  }
  const extracted = run(tar, ["-xf", archive, "-C", destDir], { cwd: path.dirname(archive) });
  if (extracted.status !== 0) fail("STAGE_SIDECAR_EXTRACT_FAILED", `cannot extract ${archive}`);
  const out = root === "." ? destDir : path.join(destDir, ...root.split("/"));
  const inside = path.relative(path.resolve(destDir), path.resolve(out));
  if (inside === ".." || inside.startsWith(`..${path.sep}`) || path.isAbsolute(inside)) fail("STAGE_SIDECAR_EXTRACT_FAILED", `${root} of ${archive} resolves outside the extraction directory`);
  return out;
}

export function sevenZipCandidates({ explicit, env = process.env, platform = process.platform } = {}) {
  const list = [];
  if (explicit) list.push(explicit);
  else if (env.RIGHTKIT_SEVEN_ZIP) list.push(env.RIGHTKIT_SEVEN_ZIP);
  list.push("7z");
  if (platform === "win32") for (const base of [env.ProgramFiles ?? "C:\\Program Files", env["ProgramFiles(x86)"] ?? "C:\\Program Files (x86)"]) list.push(path.win32.join(base, "7-Zip", "7z.exe"));
  return [...new Set(list)];
}

export function defaultExtractNsisMember({ archive, fileName, destDir, expectedSha256, installerSha256, run = defaultRun, sevenZip, env = process.env, platform = process.platform, readFile = nodeFs.readFileSync, exists = nodeFs.existsSync }) {
  const wanted = normalizeArchiveMember(fileName);
  const who = `NSIS installer ${installerSha256 ?? archive} member ${JSON.stringify(fileName)}`;
  if (wanted.error) fail("STAGE_SIDECAR_EXTRACT_FAILED", `${who} ${wanted.error}`);
  if (!SHA256.test(expectedSha256 ?? "")) fail("STAGE_SIDECAR_EXTRACT_FAILED", `${who}: a pinned member sha256 is required`);
  let tool;
  let lastError = "not found";
  for (const candidate of sevenZipCandidates({ explicit: sevenZip, env, platform })) {
    const result = run(candidate, ["x", "-y", `-o${destDir}`, archive, wanted.value], { cwd: path.dirname(archive) });
    if (result.error || result.status === null || result.status === undefined) { lastError = result.error?.message ?? "could not start"; continue; }
    tool = candidate;
    if (result.status !== 0) fail("STAGE_SIDECAR_EXTRACT_FAILED", `${who}: ${candidate} exited ${result.status}; nothing staged`);
    break;
  }
  if (!tool) fail("STAGE_SIDECAR_EXTRACT_FAILED", `${who}: 7-Zip is required and was not found (${lastError}); install 7-Zip or set RIGHTKIT_SEVEN_ZIP; nothing staged`);
  const out = path.join(destDir, ...wanted.value.split("/"));
  const inside = path.relative(path.resolve(destDir), path.resolve(out));
  if (!inside || inside === ".." || inside.startsWith(`..${path.sep}`) || path.isAbsolute(inside)) fail("STAGE_SIDECAR_EXTRACT_FAILED", `${who} resolves outside the extraction directory`);
  if (!exists(out)) fail("STAGE_SIDECAR_EXTRACT_FAILED", `${who}: member not found after extraction; nothing staged`);
  const actual = sha256Of(readFile(out));
  if (actual !== expectedSha256) fail("STAGE_SIDECAR_HASH_MISMATCH", `${who}: sha256 is ${actual}, expected ${expectedSha256}; nothing staged`, { expected: expectedSha256, actual });
  return out;
}

async function defaultFetchBytes(url) {
  if (!url.startsWith("https://")) fail("STAGE_SIDECAR_CONFIG_INVALID", `refusing a non-https archive URL: ${url}`);
  const response = await fetch(url);
  if (!response.ok) fail("STAGE_SIDECAR_DOWNLOAD_FAILED", `GET ${url} failed with ${response.status}`);
  return Buffer.from(await response.arrayBuffer());
}

// The metadata query that locates a { crate } catalog: in the app root, or in the Cargo workspace its `manifest` names.
export function catalogMetadataArgs(spec, appRoot) {
  return ["metadata", "--frozen", "--format-version", "1", ...(spec.manifest ? ["--manifest-path", path.resolve(appRoot, spec.manifest)] : [])];
}

function resolveCatalogFile(spec, ctx, kind) {
  const label = kind === "ffmpeg" ? "rightkit-ffmpeg" : "native-libraries";
  if (spec.via === "absolute") return requireSnapshotSource(ctx, spec.file, `the ${label} catalog`);
  if (spec.via === "path") return requireSnapshotSource(ctx, path.resolve(ctx.appRoot, spec.file), `the ${label} catalog`);
  if (spec.via === "crate") {
    const meta = sidecarCargoMetadata(ctx.appRoot, catalogMetadataArgs(spec, ctx.appRoot), ctx.env ?? process.env);
    let packages;
    try { packages = JSON.parse(meta.stdout).packages; } catch {  }
    if (meta?.status !== 0 || !Array.isArray(packages)) fail("STAGE_SIDECAR_CATALOG_UNREADABLE", `the ${label} catalog crate ${spec.crate} cannot be located: the workspace metadata query failed`, { crate: spec.crate });
    const found = packages.filter((pkg) => pkg.name === spec.crate && typeof pkg.manifest_path === "string");
    if (found.length !== 1) fail("STAGE_SIDECAR_CATALOG_UNREADABLE", `the ${label} catalog crate ${spec.crate} matches ${found.length} packages in this workspace's dependency graph, expected exactly one`, { crate: spec.crate });
    return path.join(path.dirname(found[0].manifest_path), ...spec.file.split("/"));
  }
  const parts = spec.file.split("/");
  for (let dir = ctx.appRoot; ; dir = path.dirname(dir)) {
    const candidate = path.join(dir, "node_modules", ...spec.pkg.split("/"), ...parts);
    if (ctx.fs.existsSync(candidate)) return candidate;
    if (path.dirname(dir) === dir) break;
  }
  return fail("STAGE_SIDECAR_CATALOG_UNREADABLE", `the ${label} catalog ${spec.pkg}/${spec.file} was not found in any node_modules above ${ctx.appRoot}`, { pkg: spec.pkg });
}

function readJsonCatalog(entryCatalog, appRoot, fs, what) {
  const file = path.resolve(appRoot, entryCatalog);
  let bytes;
  try { bytes = fs.readFileSync(file); } catch (error) { fail("STAGE_SIDECAR_CATALOG_UNREADABLE", `cannot read the ${what} catalog ${file}`, { cause: error }); }
  try { return { catalog: JSON.parse(String(bytes)), catalogBytes: bytes, crateDir: path.resolve(path.dirname(file), "..") }; } catch (error) { fail("STAGE_SIDECAR_CATALOG_UNREADABLE", `the ${what} catalog ${file} is not JSON`, { cause: error }); }
}

function artifactFromStream(stdout, bin) {
  let found;
  for (const line of String(stdout ?? "").split("\n")) {
    if (!line.startsWith("{")) continue;
    try {
      const message = JSON.parse(line);
      if (message.reason === "compiler-artifact" && message.executable && message.target?.name === bin && (message.target.kind ?? ["bin"]).includes("bin")) found = message.executable;
    } catch {  }
  }
  return found;
}

export function builtBinaryCandidates({ targetDir, targetDirs, triple, profile, bin, windows }) {
  const file = windows ? `${bin}.exe` : bin;
  const dir = profileDirectory(profile);
  const roots = [...new Set([...(targetDirs ?? []), ...(targetDir ? [targetDir] : [])])];
  return roots.flatMap((root) => [path.join(root, triple, dir, file), path.join(root, dir, file)]);
}

function cleanDest(ctx, entry, dest, { directory = false } = {}) {
  if (!entry.clean) return;
  const refuse = (reason) => fail("STAGE_SIDECAR_CLEAN_REFUSED", `refusing to clean ${dest}: ${reason}`, { dest });
  const protectedPaths = ctx.protectedPaths ?? [];
  const insideApp = (root, file) => { const relative = path.relative(root, file); return relative !== "" && relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative) ? relative : undefined; };
  const check = (relative, what) => {
    const key = canonicalOutput(relative.split(path.sep).join("/"));
    const hit = protectedPaths.find((protectedPath) => reaches(key, protectedPath));
    if (hit) refuse(`${what} is or contains the protected path ${hit}`);
  };
  const relative = insideApp(ctx.appRoot, dest);
  if (!relative) refuse("it is the app root or outside the app");
  check(relative, "it");
  const realpath = ctx.fs.realpathSync;
  if (typeof realpath === "function") {
    const resolveExisting = (start) => {
      for (let current = start; ; current = path.dirname(current)) {
        try { return realpath(current); } catch { if (path.dirname(current) === current) return undefined; }
      }
    };
    const realRoot = resolveExisting(ctx.appRoot);
    const realParent = resolveExisting(path.dirname(dest));
    if (!realRoot || !realParent) refuse("its parent directory cannot be resolved");
    if (realParent !== realRoot && !insideApp(realRoot, realParent)) refuse("its parent directory resolves outside the app (a symlink)");
    const realRelative = insideApp(realRoot, path.join(realParent, path.basename(dest)));
    if (!realRelative) refuse("it resolves to the app root");
    check(realRelative, "its resolved location");
  }
  ctx.log(`stage-sidecar: clean ${rel(ctx, dest)}`);
  try { ctx.fs.rmSync(dest, { recursive: directory, force: true }); } catch (error) { fail("STAGE_SIDECAR_CLEAN_REFUSED", `cannot clean ${dest} (${error.message}); a directory is only removed for a directory resource`, { dest, cause: error }); }
}

function carryMtime(ctx, dest, sources) {
  const { fs } = ctx;
  if (typeof fs.utimesSync !== "function") return;
  let newest = null;
  for (const source of sources) {
    let st; try { st = fs.statSync(source); } catch { continue; }
    const ms = Number.isFinite(st?.mtimeMs) ? Math.floor(st.mtimeMs) : st?.mtime instanceof Date ? st.mtime.getTime() : null;
    if (ms !== null && (newest === null || ms > newest)) newest = ms;
  }
  if (newest !== null) { const carried = new Date(newest); try { fs.utimesSync(dest, carried, carried); } catch {  } }
}

function copyInto(ctx, source, dest, { executable }) {
  const { fs, windows } = ctx;
  const sourceSha256 = sha256Of(fs.readFileSync(source));
  let changed = true;
  if (fs.existsSync(dest) && sha256Of(fs.readFileSync(dest)) === sourceSha256) changed = false;
  if (changed) {
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    const temporary = `${dest}.tmp-${ctx.pid}`;
    fs.copyFileSync(source, temporary);
    if (executable && !windows) fs.chmodSync(temporary, 0o755);
    fs.renameSync(temporary, dest);
  } else if (executable && !windows) fs.chmodSync(dest, 0o755);
  const sha256 = sha256Of(fs.readFileSync(dest));
  if (sha256 !== sourceSha256) fail("STAGE_SIDECAR_HASH_MISMATCH", `staged ${dest} differs from its source ${source}`, { expected: sourceSha256, actual: sha256 });
  carryMtime(ctx, dest, [source]);
  return { sha256, sizeBytes: fs.statSync(dest).size, changed };
}

const rel = (ctx, file) => path.relative(ctx.appRoot, file).replaceAll("\\", "/");

function requireSnapshotSource(ctx, file, label) {
  if (!ctx.split) return file;
  const relative = path.relative(ctx.appRoot, path.resolve(file));
  if (relative === ".." || relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative)) fail("STAGE_SIDECAR_SOURCE_OUTSIDE_SNAPSHOT", `${label} resolves to ${file}, outside the snapshot's app root ${ctx.appRoot}; a split run reads sources only from the snapshot (checkout bytes enter only as digest-pinned cache entries)`, { file });
  return file;
}
function snapshotTargetDirectory(ctx, env, manifest) {
  const resolved = sidecarCargoMetadata(ctx.appRoot, ["metadata", "--offline", "--format-version", "1", "--no-deps", ...(manifest ? ["--manifest-path", manifest] : [])], env);
  let dir;
  try { dir = JSON.parse(resolved?.stdout).target_directory; } catch {  }
  if (resolved?.error || resolved?.status !== 0 || typeof dir !== "string" || !path.isAbsolute(dir)) return { error: resolved?.error?.message ?? `exit ${resolved?.status}` };
  const roots = splitRoots(ctx);
  for (const snapshot of roots.snapshots) {
    const rel = path.relative(snapshot, dir);
    if (rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel))) return { dir: path.join(roots.checkout, rel) };
  }
  return { dir: path.resolve(dir) };
}

function splitRoots(ctx) {
  const a = path.resolve(ctx.appRoot).split(path.sep); const c = path.resolve(ctx.cacheRoot).split(path.sep);
  let n = 0;
  while (n < a.length - 1 && n < c.length - 1 && a[a.length - 1 - n] === c[c.length - 1 - n]) n += 1;
  const snapshot = a.slice(0, a.length - n).join(path.sep) || path.sep;
  const snapshots = [snapshot];
  try { snapshots.push(nodeFs.realpathSync.native(snapshot)); } catch {  }
  return { snapshots, checkout: c.slice(0, c.length - n).join(path.sep) || path.sep };
}

function splitCommandEnv(ctx) {
  if (!ctx.split) return ctx.env;
  if (carriedCargoMapOf(ctx.env)?.map) return ctx.env;
  if (ctx.splitEnv === undefined) {
    const pinned = snapshotTargetDirectory(ctx, ctx.env, null);
    ctx.splitEnv = pinned.dir ? { ...ctx.env, CARGO_TARGET_DIR: pinned.dir } : ctx.env;
  }
  return ctx.splitEnv;
}

export function runStep(ctx, command, args, options = {}) {
  const env = options.env ?? ctx.env;
  const carried = carriedCargoMapOf(env);
  if (!carried || (command === "rustright" && String(args[0]) === "cargo")) return ctx.run(command, args, options);
  const describe = `${command} ${args.join(" ")}`.trim();
  if (carried.error) fail("STAGE_SIDECAR_STEP_REFUSED", `step \`${describe}\`: ${carried.error}; a snapshot stage's step is never run around its carrier`, { command });
  const own = command === "right-release" || (command === "pnpm" && ((args[0] === "exec" && args[1] === "right-release") || args[0] === "right-release"));
  let launch;
  try {
    launch = own ? resolveCommand(command, args, { root: options.cwd, env }) : buildLaunch(command, args, { env, cwd: options.cwd, exists: ctx.fs?.existsSync });
  } catch (error) {
    if (error?.code === BUILD_LAUNCH_REFUSED) fail("STAGE_SIDECAR_STEP_REFUSED", `step \`${describe}\` of a snapshot stage is refused: ${error.message}`, { command });
    throw error;
  }
  return ctx.run(launch.command, launch.args, { ...options, env: launch.env ? { ...env, ...launch.env } : env });
}

const cacheDirFor = (ctx, dir) => (ctx.split ? path.resolve(ctx.cacheRoot, ".right-release", dir) : path.resolve(ctx.appRoot, dir));
const sliceDirFor = (ctx, triple) => (ctx.split ? path.resolve(ctx.cacheRoot, SLICE_ROOT, triple) : `${SLICE_ROOT}/${triple}`);

function lipoArchs(ctx, file) {
  const result = ctx.run("lipo", ["-archs", file], { cwd: ctx.appRoot, env: ctx.env });
  if (result?.error || result?.status !== 0) fail("STAGE_SIDECAR_NOT_UNIVERSAL", `lipo -archs ${file} failed (${result?.error?.message ?? `exit ${result?.status}`})`, { file });
  return String(result.stdout ?? "").trim().split(/\s+/).filter(Boolean);
}

function requireUniversalFile(ctx, file, label) {
  const archs = lipoArchs(ctx, file);
  if (!(archs.includes("arm64") && archs.includes("x86_64"))) fail("STAGE_SIDECAR_NOT_UNIVERSAL", `${label} must contain arm64 and x86_64 for universal-apple-darwin, lipo -archs reports ${JSON.stringify(archs.join(" "))}`, { file, archs });
}

function lipoMergeInto(ctx, slices, dest, label, { executable = false } = {}) {
  const { fs, run, appRoot, env } = ctx;
  fs.mkdirSync(path.dirname(dest), { recursive: true });
  const temporary = `${dest}.tmp-${ctx.pid}`;
  const args = ["-create", "-output", temporary, ...slices];
  ctx.log(`stage-sidecar: lipo ${args.join(" ")}`);
  const merged = run("lipo", args, { cwd: appRoot, env });
  if (merged?.error || merged?.status !== 0) fail("STAGE_SIDECAR_BUILD_FAILED", `lipo -create of ${label} failed (${merged?.error?.message ?? `exit ${merged?.status}`})`, { stderr: tail(merged?.stderr) });
  requireUniversalFile(ctx, temporary, `${label} after lipo`);
  const sha256 = sha256Of(fs.readFileSync(temporary));
  const changed = !(fs.existsSync(dest) && sha256Of(fs.readFileSync(dest)) === sha256);
  if (executable) fs.chmodSync(temporary, 0o755);
  if (changed) fs.renameSync(temporary, dest);
  else {
    fs.rmSync(temporary, { force: true });
    if (executable) fs.chmodSync(dest, 0o755);
  }
  carryMtime(ctx, dest, slices);
  return { sha256, sizeBytes: fs.statSync(dest).size, changed };
}

function canRunTarget(ctx, t) {
  const host = ctx.host;
  if (t.arch === "universal") return host.os === "macos";
  return t.os === host.os && t.arch === host.arch;
}

const destFor = (entry, ctx) => (entry.dest ? path.resolve(ctx.appRoot, entry.dest) : path.resolve(ctx.appRoot, ctx.stageDir, stagedName(entry.name, ctx.target)));

function stageCargoBin(entry, ctx) {
  const dest = destFor(entry, ctx);
  cleanDest(ctx, entry, dest);
  if (ctx.target.arch !== "universal") return stageCargoSlice(entry, ctx, ctx.target.triple, { dest });
  const slices = SLICES.map((triple) => ({ triple, ...stageCargoBuild(entry, ctx, triple) }));
  const { fs, run, appRoot, env } = ctx;
  const temporary = `${dest}.tmp-${ctx.pid}`;
  fs.mkdirSync(path.dirname(dest), { recursive: true });
  const args = ["-create", "-output", temporary, ...slices.map((slice) => slice.source)];
  ctx.log(`stage-sidecar: lipo ${args.join(" ")}`);
  const merged = run("lipo", args, { cwd: appRoot, env });
  if (merged?.error || merged?.status !== 0) fail("STAGE_SIDECAR_BUILD_FAILED", `lipo -create of ${entry.name} failed (${merged?.error?.message ?? `exit ${merged?.status}`})`, { package: entry.package, stderr: tail(merged?.stderr) });
  requireUniversalFile(ctx, temporary, `${entry.name} after lipo`);
  const sha256 = sha256Of(fs.readFileSync(temporary));
  if (entry.sha256 && entry.sha256 !== sha256) fail("STAGE_SIDECAR_HASH_MISMATCH", `${entry.bin} lipo-merged to ${sha256}, expected ${entry.sha256}`, { expected: entry.sha256, actual: sha256 });
  const changed = !(fs.existsSync(dest) && sha256Of(fs.readFileSync(dest)) === sha256);
  fs.chmodSync(temporary, 0o755);
  fs.renameSync(temporary, dest);
  carryMtime(ctx, dest, slices.map((slice) => slice.source));
  const thin = entry.dest ? [] : slices.map((slice) => {
    const thinDest = path.resolve(ctx.appRoot, ctx.stageDir, stagedName(entry.name, parseTargetTriple(slice.triple)));
    const copied = copyInto(ctx, slice.source, thinDest, { executable: true });
    return { kind: "cargo-bin", name: entry.name, path: rel(ctx, thinDest), ...copied, sourceSha256: slice.sourceSha256, package: entry.package, bin: entry.bin, profile: entry.profile, features: entry.features, externalBin: false, sliceOf: rel(ctx, dest), triple: slice.triple };
  });
  return [{ kind: "cargo-bin", name: entry.name, path: rel(ctx, dest), sha256, sizeBytes: fs.statSync(dest).size, changed, sourceSha256: sha256, package: entry.package, bin: entry.bin, profile: entry.profile, features: entry.features, externalBin: !entry.dest, slices: slices.map((slice) => ({ triple: slice.triple, sha256: slice.sourceSha256 })) }, ...thin];
}

function stageCargoSlice(entry, ctx, triple, { dest }) {
  const { source, sourceSha256 } = stageCargoBuild(entry, ctx, triple, ctx.prebuilt?.get(entry.index) ?? null);
  if (entry.sha256 && entry.sha256 !== sourceSha256) fail("STAGE_SIDECAR_HASH_MISMATCH", `${entry.bin} built to ${sourceSha256}, expected ${entry.sha256}`, { expected: entry.sha256, actual: sourceSha256 });
  const copied = copyInto(ctx, source, dest, { executable: true });
  return [{ kind: "cargo-bin", name: entry.name, path: rel(ctx, dest), ...copied, sourceSha256, package: entry.package, bin: entry.bin, profile: entry.profile, features: entry.features, externalBin: !entry.dest }];
}

function cargoBuildPlan(entry, ctx, triple) {
  const { env } = ctx;
  const manifestFile = manifestFileOf(ctx, entry);
  const args = oneOutput(["cargo", "build", "--locked", ...(manifestFile ? ["--manifest-path", manifestFile] : []),
    "-p", entry.package, "--bin", entry.bin, "--target", triple,
    ...(entry.features.length ? ["--features", entry.features.join(",")] : []), "--message-format=json-render-diagnostics"]);
  let buildEnv = env;
  const carried = Boolean(carriedCargoMapOf(env)?.map);
  if (ctx.split && !carried) {
    const pinned = snapshotTargetDirectory(ctx, env, manifestFile ?? null);
    if (!pinned.dir) fail("STAGE_SIDECAR_BUILD_FAILED", `the cargo output directory for ${entry.package} cannot be resolved from the snapshot (${pinned.error}); nothing was built`, { package: entry.package });
    buildEnv = { ...env, CARGO_TARGET_DIR: pinned.dir };
  }
  return { manifestFile, args, buildEnv, carried };
}

const SELECTION_FLAGS = new Set(["-p", "--package", "--bin", "--features"]);

function withoutSelection(args) {
  const out = [];
  for (let i = 0; i < args.length; i += 1) {
    if (SELECTION_FLAGS.has(args[i])) { i += 1; continue; }
    out.push(args[i]);
  }
  return out;
}

const qualifiedFeatures = (group) => group.flatMap((entry) => entry.features.map((feature) => `${entry.package}/${feature}`));

function withSelection(args, group) {
  const out = withoutSelection(args);
  const features = qualifiedFeatures(group);
  out.splice(out.indexOf("build") + 1, 0, ...group.flatMap((entry) => ["-p", entry.package, "--bin", entry.bin]), ...(features.length ? ["--features", features.join(",")] : []));
  return out;
}

function sidecarCargoTree(cwd, args, env) {
  const cargoEnv = nonCompilingCargoEnv(env);
  const pathKey = process.platform === "win32" ? (Object.keys(cargoEnv).find((k) => k.toUpperCase() === "PATH") ?? "Path") : "PATH";
  const cargo = directCargoPath({ env: { ...cargoEnv, PATH: cargoEnv[pathKey] }, platform: process.platform }).cargo;
  const r = nodeSpawnSync(cargo ?? "cargo", ["tree", ...args], { cwd, env: cargoEnv, encoding: "utf8", maxBuffer: 1 << 28, windowsHide: true });
  return { status: r.status, stdout: String(r.stdout ?? ""), stderr: String(r.stderr ?? ""), error: r.error };
}

function resolvedFeatures(group, ctx, manifestFile, buildEnv) {
  const features = qualifiedFeatures(group);
  const args = ["--locked", ...(manifestFile ? ["--manifest-path", manifestFile] : []), ...group.flatMap((entry) => ["-p", entry.package]),
    "--target", ctx.target.triple, ...(features.length ? ["--features", features.join(",")] : []),
    "-e", "normal,build", "--prefix", "none", "--format", "{p}|{f}"];
  const tree = (ctx.cargoTree ?? sidecarCargoTree)(ctx.appRoot, args, buildEnv);
  if (tree?.error || tree?.status !== 0) return { error: tree?.error?.message ?? `cargo tree exit ${tree?.status}: ${tail(tree?.stderr)}` };
  const resolved = new Map();
  for (const line of String(tree.stdout).split("\n")) {
    const bar = line.lastIndexOf("|");
    if (bar < 0) continue;
    const id = line.slice(0, bar).replace(/ \(\*\)$/, "").trim();
    resolved.set(id, line.slice(bar + 1).replace(/ \(\*\)$/, "").trim().split(",").filter(Boolean).sort().join(","));
  }
  return { resolved };
}

// NN09: compatible cargo-bin entries (same manifest, target, profile, feature flags and output directory) build as one cargo call.
// A group stays together only while each entry's dependencies resolve to the same features alone as in the group; an entry
// that differs, or every entry when the check cannot run, builds alone, and each split is reported with its reason.
export function cargoBinGroups(entries, ctx) {
  const keyed = new Map();
  for (const entry of entries) {
    const { manifestFile, args, buildEnv } = cargoBuildPlan(entry, ctx, ctx.target.triple);
    const key = JSON.stringify([manifestFile ?? null, withoutSelection(args), [...entry.features].sort(), buildEnv.CARGO_TARGET_DIR ?? null]);
    if (!keyed.has(key)) keyed.set(key, { manifestFile, buildEnv, entries: [] });
    keyed.get(key).entries.push(entry);
  }
  const groups = [];
  for (const { manifestFile, buildEnv, entries: members } of keyed.values()) {
    if (members.length < 2) { groups.push(members); continue; }
    const alone = new Map();
    let failed = null;
    for (const entry of members) {
      const one = resolvedFeatures([entry], ctx, manifestFile, buildEnv);
      if (one.error) { failed = `${entry.package}: ${one.error}`; break; }
      alone.set(entry.index, one.resolved);
    }
    let together = members;
    while (!failed && together.length > 1) {
      const group = resolvedFeatures(together, ctx, manifestFile, buildEnv);
      if (group.error) { failed = `group: ${group.error}`; break; }
      const split = [];
      for (const entry of together) {
        // An entry whose app accepts feature unification stays in the call; it is recorded, so the measurement sees why it was not split.
        if (entry.unifyFeatures === true) {
          const differs = [...alone.get(entry.index)].filter(([id, features]) => group.resolved.get(id) !== features);
          if (differs.length) (ctx.unified ??= new Map()).set(entry.index, { name: entry.name, package: entry.package, reason: `unifyFeatures: ${differs[0][0]} resolves to [${differs[0][1]}] alone and [${group.resolved.get(differs[0][0]) ?? "absent"}] in the group${differs.length > 1 ? ` (+${differs.length - 1} more)` : ""}; the app accepts it` });
          continue;
        }
        const differs = [...alone.get(entry.index)].filter(([id, features]) => group.resolved.get(id) !== features);
        if (differs.length) {
          const [id, features] = differs[0];
          const reason = `${id} resolves to [${features}] alone and [${group.resolved.get(id) ?? "absent"}] in the group${differs.length > 1 ? ` (+${differs.length - 1} more)` : ""}`;
          ctx.warn(`stage-sidecar: NN09 split: ${entry.name} (${entry.package}) builds alone; ${reason}`);
          (ctx.splits ??= new Map()).set(entry.index, { name: entry.name, package: entry.package, reason: `feature unification: ${reason}` });
          split.push(entry);
        }
      }
      if (!split.length) break;
      for (const entry of split) groups.push([entry]);
      together = together.filter((entry) => !split.includes(entry));
    }
    if (failed) {
      ctx.warn(`stage-sidecar: NN09 split: the dependency feature check could not run (${failed}); ${members.length} sidecar build(s) run alone`);
      for (const entry of members) (ctx.splits ??= new Map()).set(entry.index, { name: entry.name, package: entry.package, reason: `the dependency feature check could not run (${failed})` });
      for (const entry of members) groups.push([entry]);
      continue;
    }
    if (together.length) groups.push(together);
  }
  return groups;
}

// AA18: a build the gate's warm-up already ran in this run is not sent to the broker again. The warm-up (--prebuild-only) writes
// each finished cargo-bin result to the run's folder (SIDECAR_PREBUILT_ENV; the gate sets it for one run's warm-up and staging only and
// removes it when the staging ends). The staging reuses a result whose program still has the sha256 recorded when its build finished,
// and builds everything else itself (Pulse t7: each of seven sidecar release builds was sent twice).
export const SIDECAR_PREBUILT_ENV = "RK_SIDECAR_PREBUILT_DIR";
// AA04 (Pulse Tier 1 t8): the staging runs beside the warm-up's builds, not after them. The gate names the warm-up's process here; the
// staging stages each sidecar as its result lands in the folder, and treats the warm-up as over once it wrote its done file or its
// process is gone. A sidecar the warm-up did not land is built by the staging itself, as before.
export const SIDECAR_WARMUP_PID_ENV = "RK_SIDECAR_WARMUP_PID";
export const warmupDoneFile = (dir, pid) => path.join(dir, `warmup-done-${pid}.json`);
const processAlive = (pid) => { try { process.kill(pid, 0); return true; } catch (error) { return error.code === "EPERM"; } };
function liveWarmupOf(ctx) {
  const dir = ctx.env?.[SIDECAR_PREBUILT_ENV]; const pid = Number(ctx.env?.[SIDECAR_WARMUP_PID_ENV]);
  if (!dir || !Number.isInteger(pid) || pid <= 0) return null;
  const fs = ctx.fs ?? nodeFs; const alive = ctx.processAlive ?? processAlive;
  return { dir, pid, over: () => fs.existsSync(warmupDoneFile(dir, pid)) || !alive(pid) };
}
function prebuiltFile(dir, entry, ctx) {
  const { manifestFile, args, buildEnv } = cargoBuildPlan(entry, ctx, ctx.target.triple);
  return path.join(dir, `${sha256Of(Buffer.from(JSON.stringify([path.resolve(ctx.appRoot), manifestFile ?? null, args, buildEnv.CARGO_TARGET_DIR ?? null])))}.json`);
}
function builtProgramOf(entry, ctx, result) {
  const fs = ctx.fs ?? nodeFs;
  const streamed = artifactFromStream(result?.stdout, entry.bin);
  if (streamed && fs.existsSync(streamed)) return streamed;
  if (typeof result?.outputDir !== "string" || !path.isAbsolute(result.outputDir)) return null;
  return builtBinaryCandidates({ targetDir: result.outputDir, targetDirs: [], triple: ctx.target.triple, profile: "release", bin: entry.bin, windows: ctx.windows }).find((file) => fs.existsSync(file)) ?? null;
}
export function savePrebuiltResults(plan, ctx, results, only = null) {
  const dir = ctx.env?.[SIDECAR_PREBUILT_ENV];
  const fs = ctx.fs ?? nodeFs;
  let kept = 0;
  if (!dir) return kept;
  for (const entry of plan.entries.filter((e) => !e.skipped && e.kind === "cargo-bin" && (!only || only.has(e.index)))) {
    const r = results.get(entry.index);
    if (!r || r.error || r.status !== 0) continue;
    const program = builtProgramOf(entry, ctx, r);
    if (!program) continue;
    try {
      fs.mkdirSync(dir, { recursive: true });
      // Written whole, then renamed: the staging may read the folder while the warm-up still lands builds (AA04).
      const file = prebuiltFile(dir, entry, ctx); const tmp = `${file}.${ctx.pid}.tmp`;
      fs.writeFileSync(tmp, JSON.stringify({ bin: entry.bin, stdout: String(r.stdout ?? ""), ...(typeof r.outputDir === "string" ? { outputDir: r.outputDir } : {}), program, sha256: sha256Of(fs.readFileSync(program)) }));
      fs.renameSync(tmp, file);
      kept += 1;
    } catch (error) { ctx.log(`stage-sidecar: the warm-up result of ${entry.bin} was not kept (${error.message}); the staging builds it`); }
  }
  return kept;
}
export function reusablePrebuiltResults(plan, ctx, { quiet = false } = {}) {
  const dir = ctx.env?.[SIDECAR_PREBUILT_ENV];
  const fs = ctx.fs ?? nodeFs;
  const out = new Map();
  if (!dir) return out;
  for (const entry of plan.entries.filter((e) => !e.skipped && e.kind === "cargo-bin")) {
    let kept;
    try { kept = JSON.parse(fs.readFileSync(prebuiltFile(dir, entry, ctx), "utf8")); } catch { continue; }
    const result = { status: 0, stdout: kept.stdout, ...(kept.outputDir ? { outputDir: kept.outputDir } : {}) };
    let now = null;
    try { now = sha256Of(fs.readFileSync(kept.program)); } catch {  }
    if (kept.bin !== entry.bin || typeof kept.sha256 !== "string" || now !== kept.sha256 || builtProgramOf(entry, ctx, result) !== kept.program) {
      if (!quiet) ctx.log(`stage-sidecar: the warm-up result of ${entry.bin} does not match its program now; the staging builds it`);
      continue;
    }
    ctx.log(`stage-sidecar: ${entry.bin} comes from this run's warm-up build (sha256 ${kept.sha256.slice(0, 12)}); it is not sent to the broker again (AA18)`);
    out.set(entry.index, result);
  }
  return out;
}

// Cargo-bin entries of one target are submitted together as carried seam calls, one per compatible group (NN09); a group's
// cargo builds its programs in parallel in the one warm target directory, and each entry stages from the group's result.
/**
 * AA04: stage each pending cargo-bin entry as its warm-up result lands. `over()` is true once the warm-up wrote its done file or its
 * process is gone; then whatever did not land is built here (`buildRest`, the staging's own sends) and staged. Entries are staged in
 * the order their results land; the caller puts the staged files back in manifest order.
 */
export async function stageAsLanded({ pending, over, landedOf, buildRest, stage, sleep, pollMs = 50 }) {
  const left = [...pending];
  while (left.length) {
    const ended = over();
    const landed = landedOf(left, !ended);
    for (const entry of left.filter((e) => landed.has(e.index))) { await stage(entry, landed.get(entry.index)); left.splice(left.indexOf(entry), 1); }
    if (ended && left.length) {
      const built = await buildRest([...left]);
      for (const entry of [...left]) { await stage(entry, built.get(entry.index) ?? null); left.splice(left.indexOf(entry), 1); }
    }
    if (left.length) await sleep(pollMs);
  }
}

async function prebuildCargoBins(plan, ctx, { min = 2, skip = new Map(), barrier = false, onLanded = null } = {}) {
  const entries = plan.entries.filter((entry) => !entry.skipped && entry.kind === "cargo-bin" && !skip.has(entry.index));
  if (entries.length < min || ctx.target.arch === "universal" || !carriedCargoMapOf(ctx.env)?.map) return new Map();
  const { runCargoOnThread } = await import("./cargo-thread.mjs");
  const groups = cargoBinGroups(entries, ctx);
  // AA04 (Pulse Tier 1 t8, pulse-windows sent 9.0 s after the broker went idle): the gate starts the warm-up beside its clippy/doc
  // pass with a start barrier. Startup, the plan and the metadata the groups need run now; the builds are sent when the gate opens the
  // barrier, as that pass's last broker job is under way, so they queue behind it and never ahead of it.
  if (barrier && startBarrierOf(ctx.env)) {
    ctx.log("stage-sidecar: ready; parked until the gate's clippy/doc pass has sent its last broker job");
    const answer = await (ctx.awaitBarrier ?? awaitStartBarrier)({ env: ctx.env, log: ctx.log });
    if (!answer.go) { ctx.log(`stage-sidecar: not sent (${answer.reason}); the staging step builds them`); return new Map(); }
  }
  const results = await Promise.all(groups.map((group) => {
    const { args, buildEnv } = cargoBuildPlan(group[0], ctx, ctx.target.triple);
    const call = group.length === 1 ? args : withSelection(args, group);
    const split = group.length === 1 ? ctx.splits?.get(group[0].index) : null;
    if (split) split.argv = call.slice(1);
    ctx.log(`stage-sidecar: rightkit ${call.join(" ")} (${group.length} program(s); ${groups.length} call(s) for ${entries.length} sidecar build(s))`);
    const sent = runCargoOnThread(call.slice(1), { cwd: ctx.appRoot, env: buildEnv, encoding: "utf8", maxBuffer: 512 * 1024 * 1024, shell: false, windowsHide: true, stdio: ["inherit", "pipe", "inherit"] });
    return onLanded ? Promise.resolve(sent).then((r) => { try { onLanded(group, r); } catch {  } return r; }) : sent;
  }));
  return new Map(groups.flatMap((group, i) => group.map((entry) => [entry.index, results[i]])));
}

function stageCargoBuild(entry, ctx, triple, prebuilt = null) {
  const { run, appRoot, fs } = ctx;
  const { manifestFile, args, buildEnv, carried } = cargoBuildPlan(entry, ctx, triple);
  if (!prebuilt) ctx.log(`stage-sidecar: rightkit ${args.join(" ")}`);
  const built = prebuilt ?? run("rustright", args, { cwd: appRoot, env: buildEnv });
  if (built?.error || built?.status !== 0) fail("STAGE_SIDECAR_BUILD_FAILED", `rustright cargo build of ${entry.package} failed (${built?.error?.message ?? `exit ${built?.status}`})`, { package: entry.package, stderr: tail(built?.stderr) });
  let source = artifactFromStream(built.stdout, entry.bin);
  if (carried && (!source || !fs.existsSync(source))) {
    const targetDir = typeof built.outputDir === "string" && path.isAbsolute(built.outputDir) ? built.outputDir : undefined;
    if (!targetDir) fail("STAGE_SIDECAR_BINARY_NOT_FOUND", `cargo reported no ${entry.bin} executable and the receipt names no output directory`, { bin: entry.bin });
    const candidates = builtBinaryCandidates({ targetDir, targetDirs: [], triple, profile: "release", bin: entry.bin, windows: ctx.windows });
    source = candidates.find((file) => fs.existsSync(file));
    if (!source) fail("STAGE_SIDECAR_BINARY_NOT_FOUND", `the build did not produce ${entry.bin} (looked in ${candidates.join(", ")})`, { bin: entry.bin, candidates });
  } else if (!source || !fs.existsSync(source)) {
    const meta = sidecarCargoMetadata(appRoot, ["metadata", "--format-version", "1", "--no-deps", ...(manifestFile ? ["--manifest-path", manifestFile] : [])], buildEnv);
    let targetDir;
    try { targetDir = JSON.parse(meta.stdout).target_directory; } catch {  }
    if (meta?.status !== 0 || typeof targetDir !== "string" || !path.isAbsolute(targetDir)) targetDir = undefined;
    const envDir = typeof buildEnv.CARGO_TARGET_DIR === "string" && buildEnv.CARGO_TARGET_DIR.trim() ? path.resolve(appRoot, buildEnv.CARGO_TARGET_DIR) : undefined;
    if (!targetDir && !envDir) fail("STAGE_SIDECAR_BINARY_NOT_FOUND", `cargo reported no ${entry.bin} executable and its target directory cannot be read`, { bin: entry.bin });
    const candidates = builtBinaryCandidates({ targetDir, targetDirs: envDir ? [envDir] : [], triple, profile: "release", bin: entry.bin, windows: ctx.windows });
    source = candidates.find((file) => fs.existsSync(file));
    if (!source) fail("STAGE_SIDECAR_BINARY_NOT_FOUND", `the build did not produce ${entry.bin} (looked in ${candidates.join(", ")})`, { bin: entry.bin, candidates });
  }
  const sourceSha256 = sha256Of(fs.readFileSync(source));
  return { source, sourceSha256 };
}

const ffmpegSourceFor = (sources, tool, arch) => { const spec = sources?.[tool]; return spec?.url || spec?.path ? spec : spec?.[arch]; };

function resolveLocalFfmpegSource(ctx, spec, tool) {
  const { fs } = ctx;
  const base = requireSnapshotSource(ctx, path.resolve(ctx.appRoot, spec.path), `the ffmpeg ${tool} source path`);
  if (fs.existsSync(base) && fs.statSync(base).isFile()) return base;
  const member = spec.member ?? `${tool}${ctx.windows ? ".exe" : ""}`;
  const candidates = [path.join(base, member), path.join(base, "bin", member)];
  const found = candidates.find((candidate) => fs.existsSync(candidate) && fs.statSync(candidate).isFile());
  if (!found) fail("STAGE_SIDECAR_BINARY_NOT_FOUND", `the local ${tool} source ${spec.path} has no ${member} (looked in ${candidates.join(", ")}); vendor the build first, nothing is downloaded for a path source`, { tool, candidates });
  return found;
}

async function fetchFfmpegSources(entry, ctx, plan, arch) {
  if (!entry.sources && entry.stage) return;
  const { fs } = ctx;
  for (const [index, file] of plan.files.entries()) {
    const archive = plan.rows?.[index]?.archive;
    const spec = entry.sources ? ffmpegSourceFor(entry.sources, file.tool, arch) : archive && { url: archive.url, sha256: archive.sha256, member: archive.member ?? file.tool };
    if (!spec) continue;
    if (fs.existsSync(file.stagedPath) && catalogContentDigest(fs.readFileSync(file.stagedPath), arch) === file.contentSha256) {
      ctx.log(`stage-sidecar: ${rel(ctx, file.stagedPath)} already staged`);
      if (!ctx.windows) fs.chmodSync(file.stagedPath, 0o755);
      continue;
    }
    if (spec.path) {
      const local = resolveLocalFfmpegSource(ctx, spec, file.tool);
      const actual = catalogContentDigest(fs.readFileSync(local), arch);
      if (actual !== file.contentSha256) fail("STAGE_SIDECAR_HASH_MISMATCH", `${local} is ${actual}, the approved catalog row ${file.artifactId} says ${file.contentSha256}; nothing staged`, { expected: file.contentSha256, actual });
      copyInto(ctx, local, file.stagedPath, { executable: true });
      continue;
    }
    const { cached } = await ensureCachedDownload(ctx, spec);
    const scratch = ctx.makeTempDir();
    try {
      const member = await ctx.extractMember({ archive: cached, fileName: spec.member, destDir: scratch });
      const actual = catalogContentDigest(fs.readFileSync(member), arch);
      if (actual !== file.contentSha256) fail("STAGE_SIDECAR_HASH_MISMATCH", `${spec.member} from ${spec.url} is ${actual}, the approved catalog row ${file.artifactId} says ${file.contentSha256}; nothing staged`, { expected: file.contentSha256, actual });
      copyInto(ctx, member, file.stagedPath, { executable: true });
    } finally {
      ctx.removeDir(scratch);
    }
  }
}

function probeFfmpegBinary(ctx, { file, tool, target, policy, row }) {
  if (!canRunTarget(ctx, target)) return "skipped-cross-target";
  const text = (result, what) => {
    if (result?.error || result?.status !== 0) fail("STAGE_SIDECAR_FFMPEG_PROBE_FAILED", `${tool} ${what} failed (${result?.error?.message ?? `exit ${result?.status}`})`, { file });
    return String(result.stdout ?? "");
  };
  const version = text(ctx.run(file, ["-version"], { cwd: ctx.appRoot, env: ctx.env }), "-version");
  const configuration = (isObject(policy) ? /^\s*configuration:(.*)$/m : /^configuration:(.*)$/m).exec(version)?.[1] ?? "";
  if (isObject(policy)) {
    if (!row || typeof row.version !== "string" || !row.version || !Array.isArray(row.requiredConfigureFlags) || !row.requiredConfigureFlags.length || row.requiredConfigureFlags.some((flag) => typeof flag !== "string" || !/^--[a-z0-9][a-z0-9-]*$/.test(flag))) fail("STAGE_SIDECAR_FFMPEG_PROBE_FAILED", `${tool} has no valid selected catalog probe requirements`, { file });
    const headline = version.split(/\r?\n/).find((line) => line.startsWith(`${tool} version `));
    if (!headline || headline.slice(`${tool} version `.length).split(/\s+/)[0] !== row.version) fail("STAGE_SIDECAR_FFMPEG_PROBE_FAILED", `${tool} version does not match catalog ${row.version}`, { file });
    const tokens = new Set(configuration.trim().split(/\s+/));
    for (const flag of row.requiredConfigureFlags) if (!tokens.has(flag)) fail("STAGE_SIDECAR_FFMPEG_PROBE_FAILED", `${tool} lacks catalog configure flag ${flag}`, { file });
    if (tool === "ffmpeg") for (const flag of policy.forbidConfigureFlags ?? []) if (tokens.has(flag)) fail("STAGE_SIDECAR_FFMPEG_PROBE_FAILED", `${tool} has forbidden configure flag ${flag}`, { file });
  }
  const unlicensed = ffmpegConfigurationProblem(configuration);
  if (unlicensed) fail("STAGE_SIDECAR_FFMPEG_PROBE_FAILED", `${tool} ${unlicensed}`, { file });
  if (tool === "ffmpeg") {
    const encoders = text(ctx.run(file, ["-hide_banner", "-encoders"], { cwd: ctx.appRoot, env: ctx.env }), "-encoders");
    const unlicensedEncoder = ffmpegEncoderProblem(encoders);
    if (unlicensedEncoder) fail("STAGE_SIDECAR_FFMPEG_PROBE_FAILED", `ffmpeg ${unlicensedEncoder}`, { file });
    if (isObject(policy)) {
      const names = new Set(encoders.split(/\r?\n/).map((line) => line.trim().split(/\s+/)).filter(([flags, name]) => /^[VAS][A-Z.]{5}$/.test(flags ?? "") && name !== "=").map((columns) => columns[1]));
      for (const name of policy.encoders ?? []) if (!names.has(name)) fail("STAGE_SIDECAR_FFMPEG_PROBE_FAILED", `ffmpeg lacks encoder ${name}`, { file });
      if (policy.filters?.length) {
        const filters = text(ctx.run(file, ["-hide_banner", "-filters"], { cwd: ctx.appRoot, env: ctx.env }), "-filters");
        const names = new Set(filters.split(/\r?\n/).map((line) => line.trim().split(/\s+/)).filter(([flags, name]) => /^[TSC.]{3}$/.test(flags ?? "") && name !== "=").map((columns) => columns[1]));
        for (const name of policy.filters) if (!names.has(name)) fail("STAGE_SIDECAR_FFMPEG_PROBE_FAILED", `ffmpeg lacks filter ${name}`, { file });
      }
    }
  }
  return "passed";
}

async function stageFfmpegSlice(entry, ctx, resolved, { config, t, writeNotices, flat = false }) {
  const { appRoot, run, env, fs } = ctx;
  const sliceRoot = ctx.split && String(config.stageDir ?? "").startsWith(SLICE_ROOT) ? ctx.cacheRoot : appRoot;
  const planned = planMediaSidecar({ config, catalog: resolved.catalog, crateDir: resolved.crateDir, crateVersion: resolved.crateVersion, catalogBytes: resolved.catalogBytes, root: sliceRoot });
  const plan = flat ? { ...planned, files: planned.files.map((file) => ({ ...file, stagedPath: path.resolve(appRoot, entry.resourceDir, file.bundledName) })) } : planned;
  await fetchFfmpegSources(entry, ctx, plan, t.arch);
  if (config.stage) {
    const universal = ctx.target.arch === "universal";
    const args = (config.stage.args ?? []).map((arg) => (universal ? String(arg).replaceAll("{arch}", t.arch).replaceAll("{triple}", t.triple).replaceAll("{stageDir}", sliceRoot === appRoot ? config.stageDir : path.resolve(sliceRoot, config.stageDir)) : arg));
    ctx.log(`stage-sidecar: ${config.stage.cmd} ${args.join(" ")}`);
    const staged = runStep(ctx, config.stage.cmd, args, { cwd: appRoot, env: splitCommandEnv(ctx) });
    if (staged?.error || staged?.status !== 0) fail("STAGE_SIDECAR_BUILD_FAILED", `ffmpeg stage command failed (${staged?.error?.message ?? `exit ${staged?.status}`})`);
  }
  const noticeFiles = writeNotices ? writeMediaSidecarNotices(plan, { exists: fs.existsSync, mkdir: fs.mkdirSync, copy: fs.copyFileSync, write: fs.writeFileSync }) : [];
  const verified = verifyStagedSidecars(plan, { exists: fs.existsSync, stat: (file) => fs.statSync(file), hashFile: (file) => sha256Of(fs.readFileSync(file)) });
  const notices = noticeFiles.map((file) => ({ name: path.basename(file), path: rel(ctx, file), sha256: sha256Of(fs.readFileSync(file)) }));
  const rows = verified.map((file) => {
    const contentDigest = catalogContentDigest(fs.readFileSync(file.stagedPath), t.arch);
    if (contentDigest !== file.contentSha256) fail("STAGE_SIDECAR_HASH_MISMATCH", `${file.tool} staged with content digest ${contentDigest}, the approved catalog row ${file.artifactId} says ${file.contentSha256}`, { expected: file.contentSha256, actual: contentDigest });
    const probe = entry.probe ? probeFfmpegBinary(ctx, { file: file.stagedPath, tool: file.tool, target: t, policy: entry.probe, row: plan.rows.find((row) => row.tool === file.tool) }) : undefined;
    const { attribution, sourceSha256 } = plan.rows.find((row) => row.id === file.artifactId);
    const upstream = { sourceArchive: { url: attribution.sourceUrl, sha256: sourceSha256 }, ...(attribution.components ? { components: attribution.components } : {}) };
    return { kind: "ffmpeg", name: file.tool, path: rel(ctx, file.stagedPath), sha256: file.preSignSha256, sizeBytes: file.preSignSizeBytes, changed: null, catalogRow: file.artifactId, version: file.version, catalogContentSha256: file.contentSha256, ...(file.variant ? { variant: file.variant } : {}), externalBin: !flat, license: "LGPL-2.1-or-later", notices, ...upstream, ...(probe ? { probe } : {}), ...(isObject(entry.probe) ? { probePolicySha256: ctx.strictProbeDigests.get(entry.index) } : {}) };
  });
  return { plan, rows };
}

async function stageFfmpegUniversal(entry, ctx, resolved) {
  const { appRoot, fs } = ctx;
  const results = [];
  for (const slice of entry.slices) {
    results.push({ slice, ...(await stageFfmpegSlice(entry, ctx, resolved, { config: slice.media, t: parseTargetTriple(slice.triple), writeNotices: false })) });
  }
  const toApp = (file) => {
    if (!ctx.split) return file;
    const relative = path.relative(ctx.cacheRoot, file);
    return relative === ".." || relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative) ? file : path.resolve(appRoot, relative);
  };
  const noticeByDest = new Map();
  for (const { plan } of results) for (const notice of plan.notices) noticeByDest.set(toApp(notice.dest), { ...notice, dest: toApp(notice.dest) });
  const rowsById = new Map();
  for (const { plan } of results) for (const row of plan.rows) rowsById.set(row.id, row);
  const combined = {
    notices: [...noticeByDest.values()],
    offerPath: toApp(results[0].plan.offerPath),
    offer: sourceOfferText({ rows: [...rowsById.values()], contact: entry.media.notices.sourceOfferContact, crateVersion: resolved.crateVersion }),
  };
  const noticeFiles = writeMediaSidecarNotices(combined, { exists: fs.existsSync, mkdir: fs.mkdirSync, copy: fs.copyFileSync, write: fs.writeFileSync });
  const notices = noticeFiles.map((file) => ({ name: path.basename(file), path: rel(ctx, file), sha256: sha256Of(fs.readFileSync(file)) }));
  return entry.media.tools.map((tool) => {
    const parts = results.map(({ slice, rows }) => ({ slice, row: rows.find((row) => row.name === tool) }));
    const dest = path.resolve(appRoot, ffmpegOutput(entry, ctx.stageDir, tool, ctx.target));
    const merged = lipoMergeInto(ctx, parts.map(({ row }) => path.resolve(appRoot, row.path)), dest, `ffmpeg sidecar ${tool}`, { executable: true });
    const hostSlice = results.find(({ slice }) => slice.arch === ctx.host.arch);
    const row = hostSlice?.plan.rows.find((item) => item.tool === tool);
    const probe = entry.probe ? probeFfmpegBinary(ctx, { file: dest, tool, target: ctx.target, policy: entry.probe, row }) : undefined;
    return {
      kind: "ffmpeg", name: tool, path: rel(ctx, dest), ...merged, sourceSha256: merged.sha256, catalogRow: parts.map(({ row }) => row.catalogRow).join("+"), version: parts[0].row.version,
      externalBin: !entry.resourceDir, license: "LGPL-2.1-or-later", notices, sourceArchive: parts[0].row.sourceArchive, components: parts[0].row.components, ...(probe ? { probe } : {}), ...(isObject(entry.probe) ? { probePolicySha256: ctx.strictProbeDigests.get(entry.index) } : {}),
      slices: parts.map(({ slice, row }) => ({ triple: slice.triple, sha256: row.sha256, catalogRow: row.catalogRow, catalogContentSha256: row.catalogContentSha256 })),
    };
  });
}

async function loadMediaCatalogOf(entry, ctx) {
  if (ctx.mediaCatalogs.has(entry)) return ctx.mediaCatalogs.get(entry);
  let loaded = await ctx.loadMediaCatalog({ config: entry.media, appRoot: ctx.appRoot, entry });
  if (!loaded) {
    if (!entry.catalogSpec) fail("STAGE_SIDECAR_CATALOG_UNREADABLE", "ffmpeg needs a catalog (the rightkit-ffmpeg artifacts.json: a path, { crate } or { npm }) or deps.loadMediaCatalog");
    loaded = readJsonCatalog(resolveCatalogFile(entry.catalogSpec, ctx, "ffmpeg"), ctx.appRoot, ctx.fs, "rightkit-ffmpeg");
  }
  ctx.mediaCatalogs.set(entry, loaded);
  return loaded;
}

async function claimRuntimeNotices(plan, ctx) {
  const runtimeDirs = plan.entries.filter((entry) => !entry.skipped && entry.kind === "runtime-manifest").map((entry) => canonicalOutput(entry.dir));
  const notices = new Map();
  const prefixes = new Map();
  const register = (output) => {
    const parts = output.split("/");
    for (let index = 1; index <= parts.length; index += 1) {
      const spelling = parts.slice(0, index).join("/");
      const key = canonicalOutput(spelling);
      if (prefixes.has(key) && prefixes.get(key) !== spelling) fail("STAGE_SIDECAR_CONFIG_INVALID", `case-colliding runtime path ${spelling}`);
      prefixes.set(key, spelling);
    }
  };
  const outputs = [...plan.claims];
  for (const claim of outputs) if (runtimeDirs.some((dir) => claim.key.startsWith(`${dir}/`))) { register(claim.output); checkRuntimeBundleOutput(ctx.appRoot, claim.output, ctx.fs); }
  for (const entry of plan.entries.filter((item) => !item.skipped && (item.kind === "onnxruntime" || item.kind === "native-library"))) {
    const loaded = await loadNativeCatalogOf(entry, ctx);
    const targets = plan.target.arch === "universal" ? SLICES.map((triple) => parseTargetTriple(triple)) : [plan.target];
    for (const target of targets) for (const item of planNativeSet(entry, ctx, loaded, target)) {
      const output = `${entry.resourceDir}/${item.outName}`;
      const key = canonicalOutput(output);
      if (runtimeDirs.some((dir) => key.startsWith(`${dir}/`))) { register(output); checkRuntimeBundleOutput(ctx.appRoot, output, ctx.fs); }
      if (!outputs.some((claim) => claim.key === key)) outputs.push({ key, output, label: `sidecars[${entry.index}]` });
    }
  }
  const add = (dest, bytes, label) => {
    const output = rel(ctx, dest);
    const key = canonicalOutput(output);
    if (!runtimeDirs.some((dir) => key.startsWith(`${dir}/`))) return;
    register(output);
    checkRuntimeBundleOutput(ctx.appRoot, output, ctx.fs);
    const digest = sha256Of(bytes);
    const previous = notices.get(key);
    if (previous && (previous.output !== output || previous.digest !== digest)) fail("STAGE_SIDECAR_CONFIG_INVALID", `conflicting notices write ${output}`);
    const noticeClaims = [...notices.entries()].map(([noticeKey, notice]) => ({ key: noticeKey, output: notice.output, label: "another notice" }));
    const clash = findClaimClash([...outputs, ...noticeClaims], key);
    if (clash && !(previous && clash.key === key && clash.label === "another notice")) fail("STAGE_SIDECAR_CONFIG_INVALID", `${label} notice ${output} overlaps ${clash.label} output ${clash.output}`);
    notices.set(key, { output, digest });
  };
  for (const entry of plan.entries.filter((item) => !item.skipped)) {
    if (entry.kind === "onnxruntime" || entry.kind === "native-library") {
      const loaded = await loadNativeCatalogOf(entry, ctx);
      const targets = plan.target.arch === "universal" ? SLICES.map((triple) => parseTargetTriple(triple)) : [plan.target];
      for (const target of targets) for (const item of planNativeSet(entry, ctx, loaded, target)) {
        if (!Array.isArray(item.row.noticeFiles) || !item.row.noticeFiles.length) fail("STAGE_SIDECAR_NOTICE_MISSING", `${item.row.id} has no notices`);
        for (const notice of item.row.noticeFiles) {
          const normalized = String(notice).replaceAll("\\", "/");
          if (path.isAbsolute(notice) || normalized.split("/").includes("..")) fail("STAGE_SIDECAR_NOTICE_MISSING", `notice escapes catalog: ${notice}`);
          const source = path.join(loaded.crateDir, ...normalized.split("/"));
          add(path.resolve(ctx.appRoot, entry.licenseDir, path.posix.basename(normalized)), ctx.fs.readFileSync(source), item.row.id);
        }
      }
    } else if (entry.kind === "ffmpeg") {
      const loaded = await loadMediaCatalogOf(entry, ctx);
      const configs = plan.target.arch === "universal" ? entry.slices.map((slice) => slice.media) : [entry.media];
      const plans = configs.map((config) => planMediaSidecar({ config, catalog: loaded.catalog, crateDir: loaded.crateDir, crateVersion: loaded.crateVersion, catalogBytes: loaded.catalogBytes, root: ctx.appRoot }));
      const rows = new Map();
      for (const part of plans) {
        for (const notice of part.notices) add(notice.dest, ctx.fs.readFileSync(notice.source), "ffmpeg");
        for (const row of part.rows) rows.set(row.id, row);
      }
      const offer = plan.target.arch === "universal" ? sourceOfferText({ rows: [...rows.values()], contact: entry.media.notices.sourceOfferContact, crateVersion: loaded.crateVersion }) : plans[0].offer;
      add(plans[0].offerPath, Buffer.from(offer), "ffmpeg");
    }
  }
  ctx.runtimeNotices = notices;
  ctx.runtimeNoticeDigest = sha256Of(Buffer.from(JSON.stringify([...notices.entries()].sort())));
}

async function stageFfmpeg(entry, ctx) {
  const { appRoot, fs, target } = ctx;
  const config = entry.media;
  try {
    const resolved = await loadMediaCatalogOf(entry, ctx);
    if (target.arch === "universal") return await stageFfmpegUniversal(entry, ctx, resolved);
    return (await stageFfmpegSlice(entry, ctx, resolved, { config, t: target, writeNotices: true, flat: Boolean(entry.resourceDir) })).rows;
  } catch (error) {
    if (error instanceof StageSidecarError || error instanceof ContentDigestError) throw error;
    return fail("STAGE_SIDECAR_FFMPEG_FAILED", `ffmpeg sidecar (${target.triple}): ${error.message}`, { cause: error, causeCode: error.code });
  }
}

const SERVING_STATUS = new Set(["approved", "pinned"]);

const appleThin = (t) => t.os === "macos" && (t.arch === "aarch64" || t.arch === "x86_64");
const rowServes = (row, t) => row.os === t.os && (row.arch === t.arch || (appleThin(t) && row.arch === "universal"));

function selectNativeRows(loaded, entry, t, where) {
  const candidates = (loaded.catalog?.libraries ?? []).filter((row) => row.library === entry.library && row.version === entry.version && row.os === t.os);
  const serving = candidates.filter((row) => SERVING_STATUS.has(row.status));
  const exact = serving.filter((row) => row.arch === t.arch);
  const hits = exact.length ? exact : appleThin(t) ? serving.filter((row) => row.arch === "universal") : [];
  if (hits.length > 1 && entry.kind === "onnxruntime") return fail("STAGE_SIDECAR_NOT_APPROVED", `the native catalog has ${hits.length} ${where} rows`);
  if (hits.length) return hits;
  const unserved = candidates.filter((row) => row.arch === t.arch);
  if (unserved.length === 0) return fail("STAGE_SIDECAR_NOT_APPROVED", `the native catalog has no ${where} row`);
  if (unserved.length === 1) return fail("STAGE_SIDECAR_NOT_APPROVED", `the ${where} row ${unserved[0].id} is ${unserved[0].status}, not approved or pinned`);
  return fail("STAGE_SIDECAR_NOT_APPROVED", `the ${where} rows ${unserved.map((row) => `${row.id} (${row.status})`).join(", ")} are not approved or pinned`);
}

function nativeCompanionRows(loaded, parent, t) {
  if (parent.companions === undefined) return [];
  if (!Array.isArray(parent.companions) || parent.companions.some((id) => typeof id !== "string" || !id)) return fail("STAGE_SIDECAR_NOT_APPROVED", `the row ${parent.id} lists companions that are not catalog row ids`);
  return parent.companions.map((id) => {
    const found = (loaded.catalog?.libraries ?? []).filter((row) => row.id === id);
    if (found.length !== 1) return fail("STAGE_SIDECAR_NOT_APPROVED", `the companion ${id} of ${parent.id} matches ${found.length} native catalog rows, expected exactly one`);
    const [row] = found;
    if (!rowServes(row, t)) return fail("STAGE_SIDECAR_NOT_APPROVED", `the companion ${id} of ${parent.id} is a ${row.os}/${row.arch} row, it does not serve ${t.os}/${t.arch}`);
    if (!SERVING_STATUS.has(row.status)) return fail("STAGE_SIDECAR_NOT_APPROVED", `the companion ${id} of ${parent.id} is ${row.status}, not approved or pinned`);
    if (Array.isArray(row.companions) && row.companions.length) return fail("STAGE_SIDECAR_NOT_APPROVED", `the companion ${id} of ${parent.id} lists companions of its own, which are not staged`);
    return row;
  });
}

function checkNativeRow(entry, row, where) {
  const bad = (message) => fail("STAGE_SIDECAR_NOT_APPROVED", `the ${where} row ${row.id} ${message}`);
  const native = entry.kind === "native-library";
  if (row.hostProof !== undefined && (row.hostProof !== "never-run" || row.status === "approved")) bad(`carries hostProof ${JSON.stringify(row.hostProof)}; only "never-run" is defined, and never on an approved row`);
  if (!native && row.sha256 === undefined) bad("has no sha256");
  if (row.artifactFileName === undefined) bad("has no artifactFileName");
  if (typeof row.artifactFileName !== "string" || !NAME.test(row.artifactFileName)) bad(`has an artifactFileName that is not a bare file name: ${JSON.stringify(row.artifactFileName)}`);
  const digest = (value, name) => { if (value !== undefined && !(typeof value === "string" && SHA256.test(value))) bad(`${name} is not a lowercase 64-hex SHA-256`); };
  digest(row.sha256, "sha256");
  if (native) {
    digest(row.contentSha256, "contentSha256");
    if (row.contentSha256ByArch !== undefined) {
      if (!isObject(row.contentSha256ByArch) || Object.keys(row.contentSha256ByArch).sort().join() !== SOURCE_ARCHES.join()) bad("contentSha256ByArch must be exactly { aarch64, x86_64 }");
      for (const arch of SOURCE_ARCHES) digest(row.contentSha256ByArch[arch], `contentSha256ByArch.${arch}`);
    }
    if (row.arch === "universal" && row.contentSha256 !== undefined) bad("is a universal row: it pins contentSha256ByArch, not contentSha256");
    if (row.arch !== "universal" && row.contentSha256ByArch !== undefined) bad("pins contentSha256ByArch, which only a universal row carries");
    if (row.sha256 === undefined && row.contentSha256 === undefined && row.contentSha256ByArch === undefined) bad("pins no digest (sha256, contentSha256 or contentSha256ByArch), so it never serves");
  }
  if (row.archive !== undefined || !native) {
    const { archive } = row;
    if (!isObject(archive) || typeof archive.url !== "string" || !/^https:\/\/[^\s/]+\/\S*$/.test(archive.url) || typeof archive.sha256 !== "string" || !SHA256.test(archive.sha256)) bad("has no valid archive (an https url and a sha256 digest)");
    if (!archiveFileName(archive.url)) bad("has an archive url that names no file");
  }
}

function archiveFileName(url) {
  try { return path.posix.basename(new URL(url).pathname); } catch { return ""; }
}

function nativeArchiveMember(row) {
  if (row.archive.member !== undefined) return row.archive.member;
  const archiveName = archiveFileName(row.archive.url);
  if (row.os === "macos" && archiveName.endsWith(".zip")) return `${archiveName.slice(0, -".zip".length)}/lib/${row.artifactFileName}`;
  return row.artifactFileName;
}

function planNativeSet(entry, ctx, loaded, t) {
  const where = `${entry.library} ${entry.version} ${t.os}/${t.arch}`;
  const hits = selectNativeRows(loaded, entry, t, where);
  let primary = hits;
  if (!entry.files) {
    for (const row of loaded.catalog?.libraries ?? []) {
      if (row.library === entry.library && row.version === entry.version && row.os === t.os && row.arch === t.arch && !SERVING_STATUS.has(row.status)) ctx.warn(`stage-sidecar: not staging ${row.id} (${row.status}); only approved or pinned rows are staged`);
    }
  } else {
    primary = entry.files.map((name) => {
      const named = hits.filter((row) => row.artifactFileName === name);
      if (named.length === 1) return named[0];
      if (named.length > 1) return fail("STAGE_SIDECAR_NOT_APPROVED", `the native catalog has ${named.length} ${where} rows for ${name}`);
      const unserved = (loaded.catalog?.libraries ?? []).find((row) => row.library === entry.library && row.version === entry.version && row.os === t.os && row.arch === t.arch && row.artifactFileName === name);
      return fail("STAGE_SIDECAR_NOT_APPROVED", unserved ? `the ${where} row ${unserved.id} for ${name} is ${unserved.status}, not approved or pinned` : `the native catalog has no ${where} row for ${name}`);
    });
  }
  for (const row of primary) {
    const same = primary.filter((other) => (other.artifactFileName ?? other.id) === (row.artifactFileName ?? row.id));
    if (same.length > 1) return fail("STAGE_SIDECAR_NOT_APPROVED", `the native catalog has ${same.length} ${where} rows for ${row.artifactFileName}`);
  }
  if (entry.as && primary.length > 1) fail("STAGE_SIDECAR_CONFIG_INVALID", `as ${JSON.stringify(entry.as)} renames one file, but the ${where} rows stage ${primary.length} (${primary.map((row) => row.artifactFileName).join(", ")}); drop as, or name one file in files`);
  const items = primary.map((row) => ({ row, outName: entry.as ?? row.artifactFileName, where }));
  if (entry.companions) {
    for (const parent of primary) {
      for (const row of nativeCompanionRows(loaded, parent, t)) {
        if (!items.some((item) => item.row.id === row.id)) items.push({ row, outName: row.artifactFileName, where: `${row.library} ${row.version} ${t.os}/${t.arch}`, companionOf: parent.id });
      }
    }
  }
  for (const item of items) checkNativeRow(entry, item.row, item.where);
  for (const item of items) {
    const clash = items.find((other) => other !== item && other.outName.toLowerCase() === item.outName.toLowerCase());
    if (clash) fail("STAGE_SIDECAR_NOT_APPROVED", `the ${where} rows ${item.row.id} and ${clash.row.id} both stage ${item.outName}`);
  }
  return items;
}

function nativeDigestMismatch(entry, row, bytes, { fromSource }) {
  const checkContent = entry.kind === "native-library" && (row.contentSha256 !== undefined || row.contentSha256ByArch !== undefined);
  if (row.sha256 !== undefined && !(fromSource && checkContent)) {
    const actual = sha256Of(bytes);
    if (actual !== row.sha256) return { what: "sha256", expected: row.sha256, actual };
  }
  if (!checkContent) return undefined;
  try {
    if (row.contentSha256ByArch) {
      const identity = contentIdentity(bytes);
      for (const arch of SOURCE_ARCHES) {
        const actual = digestFor(identity, arch);
        if (actual !== row.contentSha256ByArch[arch]) return { what: `${arch} content digest`, expected: row.contentSha256ByArch[arch], actual };
      }
      return undefined;
    }
    const identity = contentIdentity(bytes);
    if (identity.format === "macho-universal" || identity.slices.length !== 1) {
      return { what: "file identity", expected: `a thin ${row.arch} file with content digest ${row.contentSha256}`, actual: `a ${identity.format === "macho-universal" ? "universal Mach-O" : "file"} with ${identity.slices.length} slices (${identity.slices.map((slice) => slice.arch ?? "none").join(", ")}); a thin row accepts exactly one slice` };
    }
    const actual = digestFor(identity, row.arch) ?? identity.slices[0].sha256;
    return actual === row.contentSha256 ? undefined : { what: "content digest", expected: row.contentSha256, actual };
  } catch (error) {
    if (!(error instanceof ContentDigestError)) throw error;
    return { what: "content digest", expected: row.contentSha256 ?? SOURCE_ARCHES.map((arch) => row.contentSha256ByArch[arch]).join("+"), reason: error.message };
  }
}

const failNativeMismatch = (row, label, mismatch) => fail("STAGE_SIDECAR_HASH_MISMATCH",
  `${label} has ${mismatch.what} ${mismatch.actual ?? `unreadable (${mismatch.reason ?? "no matching slice"})`}, the catalog row ${row.id} pins ${mismatch.expected}; nothing staged`, { expected: mismatch.expected, actual: mismatch.actual ?? null });

async function prepareNativeFile(entry, ctx, loaded, item, { destDir, scratchDirs }) {
  const { appRoot, fs } = ctx;
  const { row, outName, where } = item;
  if (!Array.isArray(row.noticeFiles) || !row.noticeFiles.length) fail("STAGE_SIDECAR_NOTICE_MISSING", `the ${where} row ${row.id} lists no notice files; the licence must ship with the library`);
  const notices = row.noticeFiles.map((file) => {
    const normalized = String(file).replaceAll("\\", "/");
    if (path.isAbsolute(file) || normalized.split("/").includes("..")) fail("STAGE_SIDECAR_NOTICE_MISSING", `notice file path escapes the catalog crate: ${file}`);
    return { source: path.join(loaded.crateDir, ...normalized.split("/")), dest: path.resolve(appRoot, entry.licenseDir, path.posix.basename(normalized)) };
  });
  for (const { source } of notices) if (!fs.existsSync(source)) fail("STAGE_SIDECAR_NOTICE_MISSING", `notice file not found: ${source}`);

  let member;
  if (!entry.source && row.archive) {
    member = nativeArchiveMember(row);
    const memberCheck = normalizeArchiveMember(member);
    if (memberCheck.error) fail("STAGE_SIDECAR_NOT_APPROVED", `the ${where} row ${row.id} has an invalid archive member ${JSON.stringify(member)}: ${memberCheck.error}`);
  }
  const dest = path.resolve(appRoot, destDir ?? entry.resourceDir, outName);
  const prepared = { ...item, dest, notices };
  if (fs.existsSync(dest) && !nativeDigestMismatch(entry, row, fs.readFileSync(dest), { fromSource: Boolean(entry.source) })) return prepared;

  if (entry.source) {
    const file = requireSnapshotSource(ctx, path.resolve(appRoot, entry.source.dir, row.artifactFileName), `source.dir of the ${where} row ${row.id}`);
    if (!(fs.existsSync(file) && fs.statSync(file).isFile())) fail("STAGE_SIDECAR_BINARY_NOT_FOUND", `the ${where} row ${row.id} is staged from source.dir ${entry.source.dir}, which has no ${row.artifactFileName} (looked at ${file}); nothing is downloaded for a source dir`, { file });
    const mismatch = nativeDigestMismatch(entry, row, fs.readFileSync(file), { fromSource: true });
    if (mismatch) failNativeMismatch(row, file, mismatch);
    return { ...prepared, from: file };
  }
  if (!row.archive) fail("STAGE_SIDECAR_CONFIG_INVALID", `the ${where} row ${row.id} has no archive, so it is staged from a local build: set source: { dir } on this entry to the directory holding ${row.artifactFileName}`);
  const archive = path.join(cacheDirFor(ctx, entry.cacheDir), archiveFileName(row.archive.url));
  if (!(fs.existsSync(archive) && sha256Of(fs.readFileSync(archive)) === row.archive.sha256)) {
    const bytes = await ctx.fetchBytes(row.archive.url);
    const actual = sha256Of(bytes);
    if (actual !== row.archive.sha256) fail("STAGE_SIDECAR_HASH_MISMATCH", `${row.archive.url} downloaded as ${actual}, the catalog pins ${row.archive.sha256}; nothing staged`, { expected: row.archive.sha256, actual });
    fs.mkdirSync(path.dirname(archive), { recursive: true });
    fs.writeFileSync(archive, bytes);
  }
  const scratch = ctx.makeTempDir();
  scratchDirs.push(scratch);
  const library = await ctx.extractMember({ archive, fileName: member, destDir: scratch });
  const mismatch = nativeDigestMismatch(entry, row, fs.readFileSync(library), { fromSource: false });
  if (mismatch) failNativeMismatch(row, member, mismatch);
  return { ...prepared, from: library };
}

function commitNativeFile(entry, ctx, prepared) {
  const { fs } = ctx;
  const { row, dest, from } = prepared;
  if (from) {
    copyInto(ctx, from, dest, { executable: false });
    const mismatch = nativeDigestMismatch(entry, row, fs.readFileSync(dest), { fromSource: Boolean(entry.source) });
    if (mismatch) {
      fs.rmSync(dest, { force: true });
      failNativeMismatch(row, `${rel(ctx, dest)} (copied from ${from}, which changed after it was verified)`, mismatch);
    }
  } else ctx.log(`stage-sidecar: ${rel(ctx, dest)} already staged`);
  if (row.hostProof === "never-run") ctx.warn(`stage-sidecar: warning: ${row.id} has hostProof never-run: its bytes were pinned but never loaded or run on a ${row.os} host, so ${path.basename(dest)} is staged but not host-proven`);
  const staged = fs.readFileSync(dest);
  const notices = prepared.notices.map(({ source, dest: out }) => {
    fs.mkdirSync(path.dirname(out), { recursive: true });
    fs.copyFileSync(source, out);
    return { name: path.basename(out), path: rel(ctx, out), sha256: sha256Of(fs.readFileSync(out)) };
  });
  return { ...prepared, sha256: sha256Of(staged), sizeBytes: staged.length, notices };
}

async function stageNativeSet(entry, ctx, loaded, items, { destDir, beforeWrite } = {}) {
  const scratchDirs = [];
  try {
    const prepared = [];
    for (const item of items) prepared.push(await prepareNativeFile(entry, ctx, loaded, item, { destDir, scratchDirs }));
    if (beforeWrite) for (const file of prepared) beforeWrite(file);
    return prepared.map((file) => commitNativeFile(entry, ctx, file));
  } finally {
    for (const dir of scratchDirs) ctx.removeDir(dir);
  }
}

const fromArchive = (entry, row) => !entry.source && row.archive !== undefined;

const pinnedContent = (row) => ({ ...(row.contentSha256 ? { contentSha256: row.contentSha256 } : {}), ...(row.contentSha256ByArch ? { contentSha256ByArch: { ...row.contentSha256ByArch } } : {}) });

function nativeReceiptRow(entry, ctx, file, extra = {}) {
  const { row } = file;
  const alias = entry.kind === "onnxruntime";
  return {
    kind: entry.kind, ...(alias ? {} : { library: row.library }), name: file.outName, path: rel(ctx, file.dest), sha256: file.sha256, sizeBytes: file.sizeBytes, changed: null,
    catalogRow: row.id, version: row.version, ...(fromArchive(entry, row) ? { archiveSha256: row.archive.sha256 } : {}), ...(alias ? {} : pinnedContent(row)),
    license: row.licenseSpdx ?? null, notices: file.notices, externalBin: false,
    ...(row.hostProof ? { hostProof: row.hostProof } : {}), ...(file.companionOf ? { companionOf: file.companionOf } : {}), ...extra,
  };
}

async function loadNativeCatalogOf(entry, ctx) {
  if (ctx.nativeCatalogs.has(entry)) return ctx.nativeCatalogs.get(entry);
  const { appRoot, fs } = ctx;
  const loaded = await (ctx.loadNativeCatalog({ entry, appRoot }) ?? (entry.catalogSpec ? readJsonCatalog(resolveCatalogFile(entry.catalogSpec, ctx, entry.kind), appRoot, fs, "native-libraries") : undefined));
  if (!loaded) fail("STAGE_SIDECAR_CATALOG_UNREADABLE", `${entry.kind} needs a catalog path (the rightkit-ffmpeg native-libraries.json) or deps.loadNativeCatalog`);
  ctx.nativeCatalogs.set(entry, loaded);
  return loaded;
}

async function claimNativeOutputs(plan, ctx) {
  const natives = plan.entries.filter((entry) => !entry.skipped && (entry.kind === "onnxruntime" || entry.kind === "native-library"));
  if (!natives.length) return;
  const claimed = [...plan.claims];
  const quiet = { ...ctx, log: () => {}, warn: () => {} };
  const errors = [];
  for (const entry of natives) {
    const label = `sidecars[${entry.index}] (${entry.kind})`;
    let items;
    try {
      const loaded = await loadNativeCatalogOf(entry, ctx);
      items = (ctx.target.arch === "universal" ? SLICES.map((triple) => parseTargetTriple(triple)) : [ctx.target]).flatMap((t) => planNativeSet(entry, quiet, loaded, t));
    } catch { continue; }
    for (const item of items) {
      const output = `${entry.resourceDir}/${item.outName}`;
      const key = canonicalOutput(output);
      const clash = findClaimClash(claimed, key);
      if (!clash) { claimed.push({ key, output, label, ...(item.companionOf ? { companion: true } : {}) }); continue; }
      if (clash.label === label) continue;
      const companionLabel = item.companionOf ? label : clash.companion ? clash.label : undefined;
      const remedy = companionLabel ? `; drop the other entry's copy, or set companions: false on ${companionLabel} to stage the library alone` : "";
      const what = item.companionOf ? `the ${item.row.library} companion ${item.outName} of ${item.companionOf}` : `${item.outName} (catalog row ${item.row.id})`;
      errors.push(`${label} stages ${what} into ${entry.resourceDir}, which ${clash.label} also writes (${clash.output})${remedy}`);
    }
  }
  if (errors.length) fail("STAGE_SIDECAR_CONFIG_INVALID", `invalid sidecars configuration:\n${[...new Set(errors)].map((line) => `- ${line}`).join("\n")}`, { errors });
}

async function stageNativeLibrary(entry, ctx) {
  const { appRoot, fs, target } = ctx;
  const loaded = await loadNativeCatalogOf(entry, ctx);
  const rowOf = (file, extra) => nativeReceiptRow(entry, ctx, file, extra);
  if (target.arch !== "universal") {
    const staged = await stageNativeSet(entry, ctx, loaded, planNativeSet(entry, ctx, loaded, target));
    return staged.map((file) => rowOf(file));
  }
  const plans = SLICES.map((triple) => ({ triple, items: planNativeSet(entry, ctx, loaded, parseTargetTriple(triple)) }));
  const rows = plans.flatMap((plan) => plan.items.map((item) => item.row));
  if (rows.some((row) => row.arch === "universal")) {
    if (!rows.every((row) => row.arch === "universal") || plans[0].items.map((item) => item.row.id).join() !== plans[1].items.map((item) => item.row.id).join()) {
      fail("STAGE_SIDECAR_NOT_APPROVED", `the native catalog mixes a universal row with exact-arch rows (${[...new Set(rows.map((row) => row.id))].join(", ")}); universal-apple-darwin takes either one universal row or one row per arch`);
    }
    const label = (file) => `${file.row.library} ${file.row.version} ${file.row.id}`;
    const staged = await stageNativeSet(entry, ctx, loaded, plans[0].items, { beforeWrite: (file) => requireUniversalFile(ctx, file.from ?? file.dest, label(file)) });
    return staged.map((file) => rowOf(file, {
      sourceSha256: file.sha256,
      slices: SLICES.map((triple, index) => ({ triple, sha256: file.sha256, catalogRow: file.row.id, ...(fromArchive(entry, file.row) ? { archiveSha256: file.row.archive.sha256 } : {}), ...(entry.kind === "native-library" && file.row.contentSha256ByArch ? { contentSha256: file.row.contentSha256ByArch[SOURCE_ARCHES[index]] } : {}) })),
    }));
  }
  const slices = [];
  for (const plan of plans) slices.push({ triple: plan.triple, files: await stageNativeSet(entry, ctx, loaded, plan.items, { destDir: sliceDirFor(ctx, plan.triple) }) });
  const [first, second] = slices.map((slice) => slice.files.map((file) => file.outName));
  if ([...first].sort().join("\n") !== [...second].sort().join("\n")) fail("STAGE_SIDECAR_NOT_APPROVED", `the arch rows name different library files (aarch64: ${first.join(", ")}; x86_64: ${second.join(", ")}); each file needs one name on both arches (a single file can be renamed with "as")`);
  return first.map((name) => {
    const parts = slices.map((slice) => ({ triple: slice.triple, file: slice.files.find((file) => file.outName === name) }));
    const dest = path.resolve(appRoot, entry.resourceDir, name);
    const merged = lipoMergeInto(ctx, parts.map(({ file }) => file.dest), dest, `${parts[0].file.row.library} ${parts[0].file.row.version}`);
    const hostProof = parts.find(({ file }) => file.row.hostProof)?.file.row.hostProof;
    const alias = entry.kind === "onnxruntime";
    return {
      kind: entry.kind, ...(alias ? {} : { library: parts[0].file.row.library }), name, path: rel(ctx, dest), ...merged, sourceSha256: merged.sha256, catalogRow: parts.map(({ file }) => file.row.id).join("+"), version: parts[0].file.row.version,
      license: parts[0].file.row.licenseSpdx ?? null, notices: [...new Map(parts.flatMap(({ file }) => file.notices).map((notice) => [notice.path, notice])).values()], externalBin: false,
      ...(hostProof ? { hostProof } : {}), ...(parts[0].file.companionOf ? { companionOf: parts.map(({ file }) => file.companionOf).join("+") } : {}),
      slices: parts.map(({ triple, file }) => ({ triple, sha256: file.sha256, catalogRow: file.row.id, ...(fromArchive(entry, file.row) ? { archiveSha256: file.row.archive.sha256 } : {}), ...(!alias && file.row.contentSha256 ? { contentSha256: file.row.contentSha256 } : {}) })),
    };
  });
}

function listFilesRecursive(fs, dir, prefix = "") {
  const out = [];
  for (const name of [...fs.readdirSync(path.join(dir, prefix))].sort()) {
    const relative = prefix ? `${prefix}/${name}` : name;
    const stat = fs.statSync(path.join(dir, relative));
    if (stat.isDirectory()) out.push(...listFilesRecursive(fs, dir, relative));
    else if (stat.isFile()) out.push(relative);
  }
  return out;
}

function stageResourceDirectory(entry, ctx, source) {
  const { appRoot, fs } = ctx;
  if (entry.sha256) fail("STAGE_SIDECAR_CONFIG_INVALID", `resource ${entry.from} is a directory; sha256 pins one file, so drop it (every file is hashed into the receipt)`, { from: entry.from });
  if (entry.machO) fail("STAGE_SIDECAR_CONFIG_INVALID", `resource ${entry.from} is a directory; machO applies to one file`, { from: entry.from });
  const members = listFilesRecursive(fs, source);
  if (!members.length) fail("STAGE_SIDECAR_RESOURCE_MISSING", `resource directory ${entry.from} contains no files`, { from: entry.from });
  const destRoot = path.resolve(appRoot, entry.to);
  cleanDest(ctx, entry, destRoot, { directory: true });
  return members.map((member) => {
    const from = path.join(source, ...member.split("/"));
    const dest = path.join(destRoot, ...member.split("/"));
    const sourceSha256 = sha256Of(fs.readFileSync(from));
    const copied = copyInto(ctx, from, dest, { executable: false });
    return { kind: "resource", name: path.posix.basename(member), path: rel(ctx, dest), ...copied, sourceSha256, from: `${entry.from}/${member}`, externalBin: false };
  });
}

function stageResource(entry, ctx) {
  const { appRoot, fs } = ctx;
  const source = path.resolve(appRoot, entry.from);
  if (fs.existsSync(source) && fs.statSync(source).isDirectory()) return stageResourceDirectory(entry, ctx, source);
  if (!fs.existsSync(source) || !fs.statSync(source).isFile()) fail("STAGE_SIDECAR_RESOURCE_MISSING", `resource ${entry.from} is neither a file nor a directory`, { from: entry.from });
  const actual = sha256Of(fs.readFileSync(source));
  if (entry.sha256 && entry.sha256 !== actual) fail("STAGE_SIDECAR_HASH_MISMATCH", `${entry.from} is ${actual}, expected ${entry.sha256}`, { expected: entry.sha256, actual });
  if (entry.machO && ctx.target.arch === "universal") requireUniversalFile(ctx, source, `resource ${entry.from}`);
  const dest = path.resolve(appRoot, entry.to);
  cleanDest(ctx, entry, dest);
  const copied = copyInto(ctx, source, dest, { executable: false });
  return [{ kind: "resource", name: path.basename(dest), path: rel(ctx, dest), ...copied, sourceSha256: actual, from: entry.from, externalBin: false }];
}

function stageCommandDirectory(entry, ctx, source) {
  const { appRoot, fs } = ctx;
  if (!entry.dest) fail("STAGE_SIDECAR_CONFIG_INVALID", `command ${entry.name} produced a directory (${entry.output}); a directory output needs dest (it cannot be staged as <name>-<triple>)`, { name: entry.name });
  if (entry.sha256) fail("STAGE_SIDECAR_CONFIG_INVALID", `command ${entry.name} output ${entry.output} is a directory; sha256 pins one file, so drop it (every file is hashed into the receipt)`, { name: entry.name });
  if (ctx.target.arch === "universal") fail("STAGE_SIDECAR_CONFIG_INVALID", `command ${entry.name}: a directory output cannot be a universal binary; use a file output`, { name: entry.name });
  const members = listFilesRecursive(fs, source);
  if (!members.length) fail("STAGE_SIDECAR_BINARY_NOT_FOUND", `command ${entry.name} output directory ${entry.output} contains no files`, { name: entry.name, output: entry.output });
  const destRoot = path.resolve(appRoot, entry.dest);
  cleanDest(ctx, entry, destRoot, { directory: true });
  return members.map((member) => {
    const from = path.join(source, ...member.split("/"));
    const dest = path.join(destRoot, ...member.split("/"));
    const sourceSha256 = sha256Of(fs.readFileSync(from));
    const copied = copyInto(ctx, from, dest, { executable: false });
    return { kind: "command", name: entry.name, path: rel(ctx, dest), ...copied, sourceSha256, output: `${entry.output}/${member}`, externalBin: false };
  });
}

function stageCommand(entry, ctx) {
  const { appRoot, fs, run, env } = ctx;
  const cwd = entry.cwd ? path.resolve(appRoot, entry.cwd) : appRoot;
  cleanDest(ctx, entry, destFor(entry, ctx));
  ctx.log(`stage-sidecar: ${entry.cmd} ${entry.args.join(" ")}`);
  const built = runStep(ctx, entry.cmd, entry.args, { cwd, env: splitCommandEnv(ctx) });
  if (built?.error || built?.status !== 0) fail("STAGE_SIDECAR_BUILD_FAILED", `command ${entry.name} (${entry.cmd}) failed (${built?.error?.message ?? `exit ${built?.status}`})`, { name: entry.name, stderr: tail(built?.stderr) });
  const source = path.resolve(appRoot, entry.output);
  if (fs.existsSync(source) && fs.statSync(source).isDirectory()) return stageCommandDirectory(entry, ctx, source);
  if (!fs.existsSync(source) || !fs.statSync(source).isFile()) fail("STAGE_SIDECAR_BINARY_NOT_FOUND", `command ${entry.name} did not produce ${entry.output}`, { name: entry.name, output: entry.output });
  if (ctx.target.arch === "universal") requireUniversalFile(ctx, source, `command ${entry.name} output ${entry.output}`);
  const sourceSha256 = sha256Of(fs.readFileSync(source));
  if (entry.sha256 && entry.sha256 !== sourceSha256) fail("STAGE_SIDECAR_HASH_MISMATCH", `command ${entry.name} produced ${entry.output} as ${sourceSha256}, expected ${entry.sha256}; nothing staged`, { name: entry.name, expected: entry.sha256, actual: sourceSha256 });
  const dest = destFor(entry, ctx);
  const copied = copyInto(ctx, source, dest, { executable: true });
  return [{ kind: "command", name: entry.name, path: rel(ctx, dest), ...copied, sourceSha256, output: entry.output, externalBin: !entry.dest }];
}

export function sharedDownloadCache(ctx) {
  const dir = ctx.env?.RIGHT_RELEASE_DOWNLOAD_CACHE;
  if (dir === undefined || dir === "") return null;
  if (typeof dir !== "string" || !path.isAbsolute(dir) || dir.split(/[\\/]/).includes("..")) fail("STAGE_SIDECAR_CONFIG_INVALID", "RIGHT_RELEASE_DOWNLOAD_CACHE must be an absolute directory path with no .. segment");
  return path.resolve(dir, "remote");
}

async function ensureCachedDownload(ctx, { url, sha256, size, keptByMember }) {
  const { fs } = ctx;
  const shared = sharedDownloadCache(ctx);
  const local = path.resolve(ctx.cacheRoot, REMOTE_CACHE_DIR, sha256);
  const cached = shared ? path.join(shared, sha256) : local;
  for (const candidate of shared ? [cached, local] : [local]) {
    if (fs.existsSync(candidate) && sha256Of(fs.readFileSync(candidate)) === sha256) return { cached: candidate, fromCache: true };
  }
  ctx.log(`stage-sidecar: GET ${url}`);
  let response;
  try { response = await ctx.fetch(url, { redirect: "follow" }); } catch (error) { fail("STAGE_SIDECAR_DOWNLOAD_FAILED", `GET ${url} failed: ${error.message}`, { cause: error, url }); }
  if (!response?.ok) fail("STAGE_SIDECAR_DOWNLOAD_FAILED", `GET ${url} failed with ${response?.status}`, { url });
  if (typeof response.url === "string" && response.url && !response.url.startsWith("https://")) fail("STAGE_SIDECAR_DOWNLOAD_FAILED", `${url} redirected to a non-https URL: ${response.url}`, { url });
  const bytes = Buffer.from(await response.arrayBuffer());
  if (size !== undefined && bytes.length !== size) fail("STAGE_SIDECAR_HASH_MISMATCH", `${url} is ${bytes.length} bytes, expected ${size}; nothing staged`, { expectedSize: size, actualSize: bytes.length });
  const actual = sha256Of(bytes);
  const drifted = actual !== sha256;
  if (drifted && !keptByMember) fail("STAGE_SIDECAR_HASH_MISMATCH", `${url} downloaded as ${actual}, expected ${sha256}; nothing staged`, { expected: sha256, actual });
  if (drifted) ctx.warn(`stage-sidecar: ${url} downloaded as ${actual}, pinned ${sha256}; its pinned member decides. Review the archive.`);
  // A changed archive is kept under its own digest, never under the pin.
  const kept = drifted ? path.resolve(ctx.cacheRoot, REMOTE_CACHE_DIR, actual) : cached;
  fs.mkdirSync(path.dirname(kept), { recursive: true });
  const temporary = `${kept}.tmp-${ctx.pid}`;
  fs.writeFileSync(temporary, bytes);
  fs.renameSync(temporary, kept);
  return { cached: kept, fromCache: false, ...(drifted ? { archiveSha256: actual } : {}) };
}

async function stageRemoteTree(entry, ctx, { cached, fromCache, dest }) {
  const { fs } = ctx;
  const scratch = ctx.makeTempDir();
  try {
    const root = await ctx.extractTree({ archive: cached, root: entry.extractTree, destDir: scratch });
    if (!fs.existsSync(root) || !fs.statSync(root).isDirectory()) fail("STAGE_SIDECAR_EXTRACT_FAILED", `${entry.url} has no directory ${entry.extractTree}; nothing staged`, { name: entry.name });
    const members = listFilesRecursive(fs, root);
    if (!members.length) fail("STAGE_SIDECAR_EXTRACT_FAILED", `${entry.url} directory ${entry.extractTree} contains no files; nothing staged`, { name: entry.name });
    cleanDest(ctx, entry, dest, { directory: true });
    return members.map((member) => {
      const from = path.join(root, ...member.split("/"));
      const to = path.join(dest, ...member.split("/"));
      const sourceSha256 = sha256Of(fs.readFileSync(from));
      const copied = copyInto(ctx, from, to, { executable: false });
      return { kind: "remote", name: entry.name, path: rel(ctx, to), ...copied, sourceSha256, url: entry.url, cached: fromCache, externalBin: false, archiveSha256: entry.sha256, member: `${entry.extractTree === "." ? "" : `${entry.extractTree}/`}${member}` };
    });
  } finally { ctx.removeDir(scratch); }
}

async function resolveLatestDigest(ctx, entry) {
  const name = entry.latest.file ?? decodeURIComponent(new URL(entry.url).pathname.split("/").filter(Boolean).pop() ?? "");
  ctx.log(`stage-sidecar: GET ${entry.latest.checksums} (latest digest of ${name})`);
  let response;
  try { response = await ctx.fetch(entry.latest.checksums, { redirect: "follow" }); } catch (error) { fail("STAGE_SIDECAR_DOWNLOAD_FAILED", `GET ${entry.latest.checksums} failed: ${error.message}`, { cause: error, url: entry.latest.checksums }); }
  if (!response?.ok) fail("STAGE_SIDECAR_DOWNLOAD_FAILED", `GET ${entry.latest.checksums} failed with ${response?.status}`, { url: entry.latest.checksums });
  if (typeof response.url === "string" && response.url && !response.url.startsWith("https://")) fail("STAGE_SIDECAR_DOWNLOAD_FAILED", `${entry.latest.checksums} redirected to a non-https URL: ${response.url}`, { url: entry.latest.checksums });
  const rows = String(await response.text()).split(/\r?\n/).flatMap((line) => { const match = /^([0-9a-fA-F]{64})\s+\*?(.+?)\s*$/.exec(line); return match ? [{ sha256: match[1].toLowerCase(), file: match[2] }] : []; });
  const hits = rows.filter((row) => row.file === name);
  if (hits.length !== 1) fail("STAGE_SIDECAR_HASH_MISMATCH", `${entry.latest.checksums} lists ${hits.length} row(s) for ${name} (exactly one is required); nothing staged`, { name });
  return hits[0].sha256;
}

async function stageRemote(declared, ctx) {
  const { appRoot, fs } = ctx;
  const entry = declared.latest ? { ...declared, sha256: await resolveLatestDigest(ctx, declared) } : declared;
  const dest = path.resolve(appRoot, entry.dest);
  // keptByMember: the pinned member is what counts, so a dest that already holds it needs no archive.
  if (entry.keptByMember && fs.existsSync(dest) && sha256Of(fs.readFileSync(dest)) === entry.memberSha256) {
    return [{ kind: "remote", name: entry.name, path: rel(ctx, dest), ...copyInto(ctx, dest, dest, { executable: entry.executable === true }), sourceSha256: entry.memberSha256, url: entry.url, cached: true, externalBin: false, archiveSha256: entry.sha256, member: entry.extract, memberSha256: entry.memberSha256 }];
  }
  const { cached, fromCache, archiveSha256 = entry.sha256 } = await ensureCachedDownload(ctx, entry);
  if (entry.extractTree) return stageRemoteTree(entry, ctx, { cached, fromCache, dest });
  let source = cached;
  let scratch;
  try {
    let memberSha256;
    if (entry.extract) {
      scratch = ctx.makeTempDir();
      source = entry.extractKind === "nsis"
        ? await ctx.extractNsisMember({ archive: cached, fileName: entry.extract, destDir: scratch, expectedSha256: entry.memberSha256, installerSha256: entry.sha256 })
        : await ctx.extractMember({ archive: cached, fileName: entry.extract, destDir: scratch });
      memberSha256 = sha256Of(fs.readFileSync(source));
      if (entry.memberSha256 && memberSha256 !== entry.memberSha256) fail("STAGE_SIDECAR_HASH_MISMATCH", `${entry.extract} from ${entry.url} is ${memberSha256}, expected ${entry.memberSha256}; nothing staged`, { expected: entry.memberSha256, actual: memberSha256 });
    }
    cleanDest(ctx, entry, dest);
    const copied = copyInto(ctx, source, dest, { executable: entry.executable === true });
    const expected = entry.extract ? entry.memberSha256 : entry.sha256;
    if (expected && copied.sha256 !== expected) fail("STAGE_SIDECAR_HASH_MISMATCH", `staged ${entry.dest} is ${copied.sha256}, expected ${expected}`, { expected, actual: copied.sha256 });
    return [{ kind: "remote", name: entry.name, path: rel(ctx, dest), ...copied, sourceSha256: memberSha256 ?? entry.sha256, url: entry.url, cached: fromCache, externalBin: false, ...(declared.latest ? { latest: { checksums: declared.latest.checksums, resolvedSha256: entry.sha256 } } : {}), ...(entry.extract ? { archiveSha256, member: entry.extract, memberSha256 } : {}), ...(entry.extractKind ? { extractKind: entry.extractKind } : {}) }];
  } finally {
    if (scratch) ctx.removeDir(scratch);
  }
}

function checkoutPinnedSource(ctx, entry, srcDir) {
  const { fs, run, env } = ctx;
  const git = (args) => {
    const result = run("git", args, { cwd: srcDir, env });
    if (result?.error || result?.status !== 0) fail("STAGE_SIDECAR_BUILD_FAILED", `git ${args[0]} for ${entry.name} failed (${result?.error?.message ?? `exit ${result?.status}`})`, { name: entry.name, stderr: tail(result?.stderr) });
    return result;
  };
  const head = () => { const result = run("git", ["rev-parse", "HEAD"], { cwd: srcDir, env }); return result?.status === 0 ? String(result.stdout ?? "").trim() : ""; };
  if (!fs.existsSync(path.join(srcDir, ".git"))) {
    fs.mkdirSync(srcDir, { recursive: true });
    git(["init", "-q"]);
    git(["remote", "add", "origin", entry.repo]);
  } else git(["remote", "set-url", "origin", entry.repo]);
  const assertClean = (when) => {
    const dirty = run("git", ["status", "--porcelain", "--ignored"], { cwd: srcDir, env });
    if (dirty?.status !== 0 || String(dirty.stdout ?? "").trim()) fail("STAGE_SIDECAR_SOURCE_MISMATCH", `${entry.name} source checkout ${srcDir} has local, untracked or ignored files ${when}; refusing to build a tree that is not the pinned commit`, { name: entry.name, status: tail(dirty?.stdout) });
  };
  assertClean("before checkout");
  if (head() !== entry.commit) {
    ctx.log(`stage-sidecar: git fetch ${entry.repo} ${entry.commit}`);
    git(["fetch", "--depth", "1", "origin", entry.commit]);
    git(["checkout", "-q", "--force", "--detach", "FETCH_HEAD"]);
    const actual = head();
    if (actual !== entry.commit) fail("STAGE_SIDECAR_SOURCE_MISMATCH", `${entry.name} checkout is ${actual || "unreadable"}, the pin is ${entry.commit}`, { expected: entry.commit, actual });
  }
  assertClean("after checkout");
  if (fs.existsSync(path.join(srcDir, ".gitmodules"))) {
    git(["submodule", "update", "--init", "--recursive", "--checkout"]);
    const modules = git(["submodule", "status", "--recursive"]);
    const bad = String(modules.stdout ?? "").split("\n").filter((line) => /^[-+U]/.test(line));
    if (bad.length) fail("STAGE_SIDECAR_SOURCE_MISMATCH", `${entry.name} submodules are not at their pinned commits: ${bad.join("; ")}`, { name: entry.name });
    const inner = git(["submodule", "foreach", "--recursive", "git status --porcelain --ignored"]);
    if (String(inner.stdout ?? "").split("\n").some((line) => line.trim() && !/^Entering /.test(line))) fail("STAGE_SIDECAR_SOURCE_MISMATCH", `${entry.name} submodule checkout has local, untracked or ignored files; refusing to build`, { name: entry.name });
    assertClean("after submodule update");
  }
}

const VSWHERE_PARTS = ["Microsoft Visual Studio", "Installer", "vswhere.exe"];
const VS_CMAKE_PARTS = ["Common7", "IDE", "CommonExtensions", "Microsoft", "CMake", "CMake", "bin", "cmake.exe"];

function resolveCmakeBinary(ctx, entry) {
  if (entry.cmakeBin) return /[\\/]/.test(entry.cmakeBin) ? path.resolve(ctx.appRoot, entry.cmakeBin) : entry.cmakeBin;
  if (ctx.host.os !== "windows") return "cmake";
  const probe = ctx.run("where", ["cmake"], { cwd: ctx.appRoot, env: ctx.env });
  if (!probe?.error && probe?.status === 0 && String(probe.stdout ?? "").trim()) return "cmake";
  const programFiles = ctx.env["ProgramFiles(x86)"];
  if (typeof programFiles !== "string" || !programFiles) return "cmake";
  const vswhere = path.win32.join(programFiles, ...VSWHERE_PARTS);
  if (!ctx.fs.existsSync(vswhere)) return "cmake";
  const found = ctx.run(vswhere, ["-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.CMake.Project", "-property", "installationPath"], { cwd: ctx.appRoot, env: ctx.env });
  const installation = found?.error || found?.status !== 0 ? "" : String(found.stdout ?? "").split(/\r?\n/).map((line) => line.trim()).find(Boolean) ?? "";
  if (!installation) return "cmake";
  const bundled = path.win32.join(installation, ...VS_CMAKE_PARTS);
  return ctx.fs.existsSync(bundled) ? bundled : "cmake";
}

function stageCmake(entry, ctx) {
  const { appRoot, fs, run, env, target } = ctx;
  const cmake = resolveCmakeBinary(ctx, entry);
  const generator = entry.platformGenerators?.[target.platform] ?? entry.generator;
  const root = path.resolve(ctx.cacheRoot, CMAKE_ROOT, entry.name);
  const srcDir = path.join(root, "src");
  const buildDir = path.join(root, "build");
  const dest = destFor(entry, ctx);
  cleanDest(ctx, entry, dest);
  checkoutPinnedSource(ctx, entry, srcDir);
  const archFlag = target.platform !== "mac" ? undefined
    : target.arch === "universal" ? "-DCMAKE_OSX_ARCHITECTURES=arm64;x86_64"
      : `-DCMAKE_OSX_ARCHITECTURES=${target.arch === "aarch64" ? "arm64" : "x86_64"}`;
  const configure = ["-S", srcDir, "-B", buildDir, "-DCMAKE_BUILD_TYPE=Release", ...(generator ? ["-G", generator] : []), ...(entry.architecture ? ["-A", entry.architecture] : []), ...(archFlag ? [archFlag] : []), ...(entry.platformArgs[target.platform] ?? []), ...entry.cmakeArgs];
  const step = (args, label) => {
    ctx.log(`stage-sidecar: ${cmake} ${args.join(" ")}`);
    const result = runStep(ctx, cmake, args, { cwd: appRoot, env });
    if (result?.error || result?.status !== 0) fail("STAGE_SIDECAR_BUILD_FAILED", `cmake ${label} of ${entry.name} failed (${result?.error?.message ?? `exit ${result?.status}`})`, { name: entry.name, stderr: tail(result?.stderr) });
  };
  step(configure, "configure");
  step(["--build", buildDir, "--config", "Release", "--target", entry.target, "--parallel"], "build");
  const exe = ctx.windows ? ".exe" : "";
  const output = entry.output ?? `bin/${entry.target}`;
  const dir = path.posix.dirname(output);
  const file = `${path.posix.basename(output)}${exe}`;
  const candidates = [...new Set([path.join(buildDir, dir, file), path.join(buildDir, dir, "Release", file), path.join(buildDir, "Release", file)])];
  const source = candidates.find((candidate) => fs.existsSync(candidate) && fs.statSync(candidate).isFile());
  if (!source) fail("STAGE_SIDECAR_BINARY_NOT_FOUND", `the build of ${entry.name} did not produce ${output} (looked in ${candidates.join(", ")})`, { name: entry.name, candidates });
  if (target.arch === "universal") requireUniversalFile(ctx, source, `cmake build ${entry.name}`);
  const sourceSha256 = sha256Of(fs.readFileSync(source));
  if (entry.sha256 && entry.sha256 !== sourceSha256) fail("STAGE_SIDECAR_HASH_MISMATCH", `${entry.name} built to ${sourceSha256}, expected ${entry.sha256}`, { expected: entry.sha256, actual: sourceSha256 });
  const copied = copyInto(ctx, source, dest, { executable: true });
  if (entry.smoke && canRunTarget(ctx, target)) {
    const smoked = run(dest, entry.smoke, { cwd: appRoot, env });
    if (smoked?.error || smoked?.status !== 0) fail("STAGE_SIDECAR_BUILD_FAILED", `${entry.name} does not run (${entry.smoke.join(" ")}): ${smoked?.error?.message ?? `exit ${smoked?.status}`}`, { name: entry.name });
  }
  return [{ kind: "cmake", name: entry.name, path: rel(ctx, dest), ...copied, sourceSha256, repo: entry.repo, commit: entry.commit, cmakeTarget: entry.target, ...(cmake !== "cmake" ? { cmakeBin: cmake } : {}), ...(generator ? { generator } : {}), flags: configure.filter((arg) => arg.startsWith("-D")), externalBin: !entry.dest }];
}

const prebuiltPlatformKey = (t) => `${t.os}-${t.arch}`;

async function verifyPrebuilt(entry, ctx, source, slice) {
  const { appRoot, fs } = ctx;
  const platformKey = prebuiltPlatformKey(slice);
  const manifestFile = path.resolve(appRoot, entry.manifest.file);
  let manifest;
  try { manifest = JSON.parse(String(fs.readFileSync(manifestFile))); } catch (error) { fail("STAGE_SIDECAR_CATALOG_UNREADABLE", `cannot read the prebuilt manifest ${manifestFile} as JSON`, { cause: error }); }
  let node = manifest;
  for (const part of entry.manifest.entry.replaceAll("{platform}", platformKey).split(".")) node = isObject(node) ? node[part] : undefined;
  if (!isObject(node)) fail("STAGE_SIDECAR_NOT_APPROVED", `${entry.manifest.file} has no ${entry.manifest.entry.replaceAll("{platform}", platformKey)} entry for ${entry.name} on ${platformKey}`);
  const pinned = node[entry.manifest.sha256];
  if (typeof pinned !== "string" || !SHA256.test(pinned)) fail("STAGE_SIDECAR_NOT_APPROVED", `${entry.manifest.file} ${platformKey}.${entry.manifest.sha256} is not a lowercase 64-hex SHA-256`);
  if (!fs.existsSync(source) || !fs.statSync(source).isFile()) fail("STAGE_SIDECAR_BINARY_NOT_FOUND", `prebuilt ${entry.name} for ${platformKey} is missing: ${source}. Build it on its native host first; packaging never substitutes a stock binary.`, { name: entry.name, source });
  const actual = sha256Of(fs.readFileSync(source));
  if (actual !== pinned) fail("STAGE_SIDECAR_HASH_MISMATCH", `${entry.name} integrity failure: ${source} is ${actual}, ${entry.manifest.file} pins ${pinned}`, { expected: pinned, actual });
  let approval;
  if (entry.manifest.approvalSha256) {
    const expected = node[entry.manifest.approvalSha256];
    if (typeof expected !== "string" || !SHA256.test(expected)) fail("STAGE_SIDECAR_NOT_APPROVED", `${entry.manifest.file} ${platformKey}.${entry.manifest.approvalSha256} is not a lowercase 64-hex SHA-256`);
    const algorithm = entry.manifest.approvalAlgorithm ? node[entry.manifest.approvalAlgorithm] : (slice.os === "macos" ? APPROVAL_MACHO_STRIP_LINKEDIT_V1 : APPROVAL_RAW_SHA256);
    if (typeof algorithm !== "string") fail("STAGE_SIDECAR_NOT_APPROVED", `${entry.manifest.file} ${platformKey}.${entry.manifest.approvalAlgorithm} does not name an approval hash algorithm`);
    let digest;
    try { digest = await ctx.approvalDigest(source, algorithm); } catch (error) { fail("STAGE_SIDECAR_APPROVAL_FAILED", `${entry.name} approval hash (${algorithm}): ${error.message}`, { cause: error, causeCode: error.code }); }
    if (digest !== expected) fail("STAGE_SIDECAR_HASH_MISMATCH", `${entry.name} signing-independent integrity failure: ${algorithm} is ${digest}, ${entry.manifest.file} pins ${expected}`, { expected, actual: digest });
    approval = { algorithm, sha256: digest };
  }
  return { platformKey, actual, ...(approval ? { approval } : {}) };
}

async function stagePrebuilt(entry, ctx) {
  const { fs, target, appRoot } = ctx;
  const dest = destFor(entry, ctx);
  if (target.arch === "universal") {
    const parts = [];
    for (const triple of SLICES) {
      const slice = parseTargetTriple(triple);
      const from = entry.from?.[slice.arch];
      const source = from ? path.resolve(appRoot, from) : path.resolve(appRoot, ctx.stageDir, stagedName(entry.name, slice));
      parts.push({ triple, source, ...(await verifyPrebuilt(entry, ctx, source, slice)) });
    }
    const merged = lipoMergeInto(ctx, parts.map((part) => part.source), dest, `prebuilt ${entry.name}`, { executable: true });
    return [{ kind: "prebuilt", name: entry.name, path: rel(ctx, dest), ...merged, sourceSha256: merged.sha256, manifest: entry.manifest.file, platform: "macos-universal", externalBin: !entry.dest, slices: parts.map((part) => ({ triple: part.triple, sha256: part.actual, platform: part.platformKey, ...(part.approval ? { approvalAlgorithm: part.approval.algorithm, approvalSha256: part.approval.sha256 } : {}) })) }];
  }
  const declared = isObject(entry.from) ? entry.from[target.arch] : entry.from;
  if (isObject(entry.from) && !declared) fail("STAGE_SIDECAR_BINARY_NOT_FOUND", `prebuilt ${entry.name} declares from for ${Object.keys(entry.from).join(", ")}, not ${target.arch}`, { name: entry.name });
  const source = declared ? path.resolve(appRoot, declared) : dest;
  const { platformKey, actual, approval } = await verifyPrebuilt(entry, ctx, source, target);
  let copied;
  if (path.resolve(source) === path.resolve(dest)) {
    if (!ctx.windows) fs.chmodSync(dest, 0o755);
    copied = { sha256: actual, sizeBytes: fs.statSync(dest).size, changed: false };
  } else copied = copyInto(ctx, source, dest, { executable: true });
  return [{ kind: "prebuilt", name: entry.name, path: rel(ctx, dest), ...copied, sourceSha256: actual, manifest: entry.manifest.file, platform: platformKey, ...(approval ? { approvalAlgorithm: approval.algorithm, approvalSha256: approval.sha256 } : {}), externalBin: !entry.dest }];
}

function wipeStaleStageDir(ctx, plan, produced) {
  const dir = path.resolve(ctx.appRoot, ctx.stageDir);
  let listing;
  try { listing = [...ctx.fs.readdirSync(dir)]; } catch { return []; }
  const keep = new Set([...produced, path.resolve(ctx.appRoot, plan.receiptPath)].map((file) => path.resolve(file).toLowerCase()));
  const names = plan.entries.flatMap((entry) => (entry.kind === "ffmpeg" ? (entry.media?.tools ?? []) : entry.kind === "cargo-bin" || entry.kind === "command" || entry.kind === "cmake" || entry.kind === "prebuilt" ? [entry.name] : []));
  const exact = new Set(names.flatMap((name) => [`${name}-${ctx.target.triple}`, `${name}-${ctx.target.triple}.exe`]));
  const removed = [];
  for (const name of listing.sort()) {
    const file = path.join(dir, name);
    if (keep.has(file.toLowerCase()) || !exact.has(name)) continue;
    let regular = false;
    try { regular = ctx.fs.statSync(file).isFile(); } catch { regular = false; }
    if (!regular) continue;
    ctx.log(`stage-sidecar: wipe stale ${rel(ctx, file)}`);
    ctx.fs.rmSync(file, { recursive: false, force: true });
    removed.push(rel(ctx, file));
  }
  return removed;
}

export function isNestedBrokerContext(env = process.env, platform = process.platform) {
  if (directHost(platform, env ?? {})) return false;
  if (env?.RIGHTKIT_STAGE_SIDECAR_ALLOW_NESTED === "1") return false;
  const insideTauri = Boolean(env?.TAURI_ENV_PLATFORM || env?.TAURI_ENV_TARGET_TRIPLE);
  return insideTauri && (managedHost(env ?? {}, platform) || env?.RIGHTSUITE_HEAVY_WORK_OWNER === "1");
}

const needsBroker = (plan) => plan.entries.some((entry) => !entry.skipped && (entry.kind === "cargo-bin" || entry.catalogSpec?.via === "crate"));

function assertNotNested(plan, env) {
  if (needsBroker(plan) && isNestedBrokerContext(env)) {
    fail(NESTED_BROKER_CODE, "stage-sidecar needs `rustright cargo`, but it is running inside an outer broker build (a Tauri beforeBuildCommand/beforeDevCommand on a managed host), where a nested broker call exits 125. Run stage-sidecar in the recipe `prepare` step, before the Tauri build (or call it from your own script before `tauri build`), not from beforeBuildCommand.");
  }
}

export function planSidecarStaging({ manifest, target, env = process.env } = {}) {
  const plan = validateSidecarManifest(manifest, { target, mode: resolveBuildMode(env) });
  const t = plan.target;
  const outputsOf = (entry) => {
    if (entry.kind === "runtime-manifest") return [`${entry.dir}/manifest.json`];
    if (["cargo-bin", "command", "cmake", "prebuilt"].includes(entry.kind)) return [entry.dest ?? `${plan.stageDir}/${stagedName(entry.name, t)}`];
    if (entry.kind === "remote") return [entry.dest];
    if (entry.kind === "resource") return [entry.to];
    if (entry.kind === "onnxruntime" || entry.kind === "native-library") return (entry.files && !entry.as ? entry.files : [entry.as ?? "<catalog artifactFileName>"]).map((name) => `${entry.resourceDir}/${name}`);
    return (entry.media?.tools ?? []).map((tool) => ffmpegOutput(entry, plan.stageDir, tool, t));
  };
  const entries = plan.entries.map((entry) => ({
    index: entry.index, kind: entry.kind, skipped: entry.skipped, ...(entry.platforms ? { platforms: entry.platforms } : {}),
    ...(entry.skipped ? {} : { outputs: outputsOf(entry), externalBin: ["cargo-bin", "command", "cmake", "prebuilt"].includes(entry.kind) ? !entry.dest : entry.kind === "ffmpeg" && !entry.resourceDir }),
    ...(entry.kind === "cargo-bin" ? { package: entry.package, bin: entry.bin, profile: entry.profile } : {}),
    ...(entry.kind === "remote" ? { url: entry.url } : {}),
    ...(entry.kind === "native-library" ? { library: entry.library, version: entry.version } : {}),
    ...(entry.kind === "cmake" ? { repo: entry.repo, commit: entry.commit } : {}),
    ...(entry.clean ? { clean: true } : {}),
  }));
  return { target: t.triple, platform: t.platform, mode: resolveBuildMode(env), stageDir: plan.stageDir, receiptPath: plan.receiptPath, wipeStageDir: plan.wipeStageDir, nestedBrokerRisk: needsBroker(plan) && isNestedBrokerContext(env), entries };
}

/** The files a release config declares under `sidecars` for this target that no step of the build put in place. */
export function unstagedSidecars({ appRoot, manifest, target, env = process.env }) {
  if (manifest === undefined) return [];
  const present = (file) => { try { const s = nodeFs.statSync(path.resolve(appRoot, file)); return s.isDirectory() || s.size > 0; } catch { return false; } };
  return planSidecarStaging({ manifest, target, env }).entries.flatMap((entry) => entry.outputs ?? []).filter((file) => !file.includes("<") && !present(file));
}

/**
 * The programs a release config declares under `sidecars` that the finished app does not hold: staged is not shipped (CodeRight was
 * signed and notarized without its engine). A Mac app is opened and searched; a Windows installer is made from the payload, so it must carry them.
 */
export function sidecarsMissingFromApp({ platform, payload, manifest, targets, env = process.env }) {
  if (manifest === undefined) return [];
  const holds = (dir, name) => nodeFs.readdirSync(dir, { withFileTypes: true }).some((e) => (e.isDirectory() ? holds(path.join(dir, e.name), name) : e.name === name && nodeFs.statSync(path.join(dir, e.name)).size > 0));
  const apps = payload.filter((entry) => entry.role === "app").map((entry) => path.join(entry.source, "Contents")).filter((dir) => nodeFs.existsSync(dir));
  return [...new Set(targets.flatMap((target) => planSidecarStaging({ manifest, target, env }).entries
    .filter((entry) => !entry.skipped && entry.externalBin).flatMap((entry) => entry.outputs)
    .filter((file) => {
      const staged = path.posix.basename(file);
      if (platform === "mac") return apps.length > 0 && !apps.some((dir) => holds(dir, staged.replace(`-${target}`, "")) || holds(dir, staged));
      return !payload.some((entry) => entry.restoreTo === file || file.startsWith(`${entry.restoreTo}/`));
    })))];
}

export async function stageSidecars({ appRoot, manifest, target, cacheRoot, ifStale = false, prebuildOnly = false, deps = {} } = {}) {
  if (typeof appRoot !== "string" || !path.isAbsolute(appRoot)) fail("STAGE_SIDECAR_CONFIG_INVALID", "appRoot must be an absolute path");
  if (cacheRoot !== undefined && (typeof cacheRoot !== "string" || !path.isAbsolute(cacheRoot))) fail("STAGE_SIDECAR_CONFIG_INVALID", "cacheRoot must be an absolute path");
  const env = deps.env ?? process.env;
  const plan = validateSidecarManifest(manifest, { target, mode: resolveBuildMode(env) });
  const split = cacheRoot !== undefined && path.resolve(cacheRoot) !== path.resolve(appRoot);
  const fs = deps.fs ?? nodeFs;
  const run = deps.run ?? defaultRun;
  const ctx = {
    appRoot, cacheRoot: split ? path.resolve(cacheRoot) : appRoot, split, target: plan.target, stageDir: plan.stageDir, fs, env, run, protectedPaths: protectedOutputPaths(plan),
    windows: plan.target.os === "windows",
    pid: deps.pid ?? process.pid,
    host: deps.host ?? { os: { darwin: "macos", win32: "windows", linux: "linux" }[process.platform] ?? process.platform, arch: { arm64: "aarch64", x64: "x86_64" }[process.arch] ?? process.arch },
    approvalDigest: deps.approvalDigest ?? ((file, algorithm) => approvalDigest(file, algorithm)),
    log: deps.log ?? (() => {}),
    warn: deps.warn ?? deps.log ?? (() => {}),
    nativeCatalogs: new Map(),
    mediaCatalogs: new Map(),
    fetchBytes: deps.fetchBytes ?? defaultFetchBytes,
    fetch: deps.fetch ?? ((...args) => globalThis.fetch(...args)),
    extractMember: deps.extractMember ?? ((args) => defaultExtractMember({ ...args, run })),
    extractTree: deps.extractTree ?? ((args) => defaultExtractTree({ ...args, run })),
    extractNsisMember: deps.extractNsisMember ?? ((args) => defaultExtractNsisMember({ ...args, run, env, sevenZip: deps.sevenZip, readFile: fs.readFileSync, exists: fs.existsSync })),
    loadMediaCatalog: deps.loadMediaCatalog ?? (() => undefined),
    loadNativeCatalog: deps.loadNativeCatalog ?? (() => undefined),
    makeTempDir: deps.makeTempDir ?? (() => nodeFs.mkdtempSync(path.join(os.tmpdir(), "rightkit-stage-"))),
    removeDir: deps.removeDir ?? ((dir) => nodeFs.rmSync(dir, { recursive: true, force: true })),
    ...(deps.awaitBarrier ? { awaitBarrier: deps.awaitBarrier } : {}),
    ...(deps.processAlive ? { processAlive: deps.processAlive } : {}),
  };
  // GC-A35: submit this app's cargo-bin builds to the broker and stop. Nothing is claimed, cleaned, copied or written under the app or
  // its cache root, so the gate can run it beside a local step that writes the snapshot; the real staging that follows finds the builds done.
  if (prebuildOnly) {
    assertNotNested(plan, env);
    // AA04: each group's result is kept the moment it lands, so the staging beside it can stage that sidecar at once.
    let kept = 0; let prebuilt = new Map();
    const land = (group, r) => { kept += savePrebuiltResults(plan, ctx, new Map(group.map((entry) => [entry.index, r])), new Set(group.map((entry) => entry.index))); };
    try { prebuilt = deps.run ? new Map() : await prebuildCargoBins(plan, ctx, { min: 1, barrier: true, onLanded: land }); }
    finally {
      const dir = env[SIDECAR_PREBUILT_ENV];
      if (dir) { try { fs.mkdirSync(dir, { recursive: true }); fs.writeFileSync(warmupDoneFile(dir, ctx.pid), `${JSON.stringify({ pid: ctx.pid, kept })}\n`); } catch {  } }
    }
    const failed = [...prebuilt.values()].filter((r) => r?.error || r?.status !== 0).length;
    // NN09: every split is returned with its reason and the cargo argv it was sent as, so the gate records it for the run (Pulse t8:
    // run-pulse built alone because pulse-sys resolves without windows-api alone; the reason was only on the warm-up's stderr).
    const splits = [...(ctx.splits?.values() ?? [])].filter((s) => Array.isArray(s.argv));
    return { prebuildOnly: true, submitted: prebuilt.size, failed, kept, splits, files: [], externalBinNames: [] };
  }
  ctx.strictProbeDigests = new Map();
  for (const entry of plan.entries.filter((item) => !item.skipped && item.kind === "ffmpeg" && isObject(item.probe))) {
    const loaded = await loadMediaCatalogOf(entry, ctx);
    ctx.strictProbeDigests.set(entry.index, sha256Of(Buffer.from(JSON.stringify({ policy: entry.probe, catalog: loaded.catalog, target: plan.target.triple, host: ctx.host, media: entry.media }))));
  }
  const runtimeRows = new Map();
  if (plan.entries.some((entry) => !entry.skipped && entry.kind === "runtime-manifest")) {
    const catalogs = [];
    for (const entry of plan.entries.filter((item) => !item.skipped)) {
      if (entry.kind === "onnxruntime" || entry.kind === "native-library") catalogs.push([entry.index, (await loadNativeCatalogOf(entry, ctx)).catalog]);
      if (entry.kind === "ffmpeg") catalogs.push([entry.index, (await loadMediaCatalogOf(entry, ctx)).catalog]);
    }
    ctx.runtimeCatalogDigest = sha256Of(Buffer.from(JSON.stringify(catalogs)));
  }
  for (const entry of plan.entries.filter((item) => !item.skipped && item.kind === "runtime-manifest")) {
    checkRuntimeBundlePath(appRoot, entry.dir, fs);
    const producer = plan.entries.find((item) => !item.skipped && item.index < entry.index && (item.kind === "onnxruntime" || (item.kind === "native-library" && item.library === "onnxruntime")) && item.resourceDir === entry.dir);
    const catalog = await loadNativeCatalogOf(producer, ctx);
    const targets = plan.target.arch === "universal" ? SLICES.map((triple) => parseTargetTriple(triple)) : [plan.target];
    const selected = targets.map((target) => planNativeSet(producer, ctx, catalog, target).filter((item) => !item.companionOf));
    if (selected.some((items) => items.length !== 1) || selected.some((items) => items[0].row.id !== selected[0][0].row.id)) fail("STAGE_SIDECAR_NOT_APPROVED", "runtime-manifest requires one shared ONNX catalog row for its target");
    runtimeRows.set(entry.index, selected[0][0].row);
  }
  if (runtimeRows.size) {
    checkRuntimeBundleOutput(appRoot, plan.stageDir, fs);
    checkRuntimeBundleOutput(appRoot, plan.receiptPath, fs);
    await claimNativeOutputs(plan, ctx);
    await claimRuntimeNotices(plan, ctx);
  }
  const current = ifStale ? currentStageReceipt(plan, ctx, runtimeRows) : null;
  if (current) return { receipt: current, receiptPath: path.resolve(appRoot, plan.receiptPath), files: current.files, externalBinNames: current.files.filter((file) => file.externalBin).map((file) => file.name), unchanged: true };
  assertNotNested(plan, env);
  if (!runtimeRows.size) await claimNativeOutputs(plan, ctx);
  // AA04: beside a live warm-up the staging takes each landed result at once and waits only for the builds still running. A runtime
  // manifest reads the files staged before it, so a plan with one waits for the whole warm-up and stages in order, as before.
  let live = deps.run ? null : liveWarmupOf(ctx);
  const pollMs = deps.pollMs ?? 50;
  const sleep = deps.sleep ?? ((ms) => new Promise((resolve) => setTimeout(resolve, ms)));
  if (live && plan.entries.some((entry) => !entry.skipped && entry.kind === "runtime-manifest")) { while (!live.over()) await sleep(pollMs); live = null; }
  if (!deps.run) {
    const reused = reusablePrebuiltResults(plan, ctx, { quiet: Boolean(live) });
    ctx.prebuilt = new Map([...reused, ...(live ? [] : await prebuildCargoBins(plan, ctx, { skip: reused }))]);
  }
  const files = [];
  const skipped = [];
  const stageEntry = async (entry) => (entry.kind === "runtime-manifest" ? stageRuntimeManifest(entry, ctx, plan, files, runtimeRows.get(entry.index))
    : entry.kind === "cargo-bin" ? stageCargoBin(entry, ctx)
    : entry.kind === "ffmpeg" ? await stageFfmpeg(entry, ctx)
      : entry.kind === "onnxruntime" || entry.kind === "native-library" ? await stageNativeLibrary(entry, ctx)
        : entry.kind === "command" ? stageCommand(entry, ctx)
          : entry.kind === "remote" ? await stageRemote(entry, ctx)
            : entry.kind === "cmake" ? stageCmake(entry, ctx)
              : entry.kind === "prebuilt" ? await stagePrebuilt(entry, ctx)
                : stageResource(entry, ctx));
  const slots = new Map();
  const pending = [];
  for (const entry of plan.entries) {
    if (entry.skipped) { skipped.push({ kind: entry.kind, index: entry.index, platforms: entry.platforms }); continue; }
    if (live && entry.kind === "cargo-bin" && !ctx.prebuilt?.has(entry.index)) { pending.push(entry); continue; }
    const staged = await stageEntry(entry);
    slots.set(entry.index, staged);
    files.push(...staged);
  }
  if (pending.length) {
    await stageAsLanded({
      pending, over: live.over, sleep, pollMs,
      landedOf: (entries, quiet) => reusablePrebuiltResults({ entries }, ctx, { quiet }),
      buildRest: (entries) => prebuildCargoBins({ entries }, ctx),
      stage: async (entry, result) => { if (result) ctx.prebuilt.set(entry.index, result); slots.set(entry.index, await stageEntry(entry)); },
    });
  }
  if (live) files.splice(0, files.length, ...[...slots.keys()].sort((a, b) => a - b).flatMap((index) => slots.get(index)));
  if (runtimeRows.size) checkRuntimeBundleOutput(appRoot, plan.stageDir, fs);
  const wiped = plan.wipeStageDir ? wipeStaleStageDir(ctx, plan, files.map((file) => path.resolve(appRoot, file.path))) : [];
  const receipt = {
    schema: 1,
    contract: STAGE_SIDECAR_CONTRACT,
    target: plan.target.triple,
    os: plan.target.os,
    arch: plan.target.arch,
    mode: plan.mode,
    stagedAt: (deps.now ?? (() => new Date().toISOString()))(),
    files,
    skipped,
    ...(plan.wipeStageDir ? { wiped } : {}),
  };
  validateStageSidecarReceipt(receipt, { target: plan.target.triple });
  const receiptFile = path.resolve(appRoot, plan.receiptPath);
  const stable = (r) => { const { stagedAt: _t, wiped: _w, files, ...rest } = r; return JSON.stringify({ ...rest, files: (files ?? []).map(({ changed: _c, cached: _k, ...file }) => file) }); };
  const sameAs = (old) => stable(old) === stable(receipt);
  let previous = null;
  if (runtimeRows.size) checkRuntimeBundleOutput(appRoot, plan.receiptPath, fs);
  try { previous = JSON.parse(fs.readFileSync(receiptFile, "utf8")); } catch { previous = null; }
  if (previous && sameAs(previous)) return { receipt: previous, receiptPath: receiptFile, files: previous.files, externalBinNames: previous.files.filter((file) => file.externalBin).map((file) => file.name), unchanged: true };
  if (runtimeRows.size) checkRuntimeBundleOutput(appRoot, plan.receiptPath, fs);
  fs.mkdirSync(path.dirname(receiptFile), { recursive: true });
  fs.writeFileSync(receiptFile, `${JSON.stringify(receipt, null, 2)}\n`);
  return { receipt, receiptPath: receiptFile, files, externalBinNames: files.filter((file) => file.externalBin).map((file) => file.name) };
}

const runtimePlanDigest = (plan, ctx) => sha256Of(Buffer.from(JSON.stringify({ target: plan.target.triple, mode: plan.mode, entries: plan.entries, catalogDigest: ctx.runtimeCatalogDigest, noticeDigest: ctx.runtimeNoticeDigest })));

function validateRuntimeNotices(entry, ctx, rows) {
  const prefix = `${canonicalOutput(entry.dir)}/`;
  const expected = new Map([...ctx.runtimeNotices].filter(([key]) => key.startsWith(prefix)));
  const actual = new Map();
  for (const row of rows) for (const notice of row.notices ?? []) {
    const key = canonicalOutput(notice.path);
    if (!key.startsWith(prefix)) continue;
    const previous = actual.get(key);
    if (previous && (previous.output !== notice.path || previous.digest !== notice.sha256)) fail("STAGE_SIDECAR_HASH_MISMATCH", `conflicting notice receipt ${notice.path}`);
    actual.set(key, { output: notice.path, digest: notice.sha256 });
  }
  if (expected.size !== actual.size || [...expected].some(([key, value]) => actual.get(key)?.output !== value.output || actual.get(key)?.digest !== value.digest)) fail("STAGE_SIDECAR_HASH_MISMATCH", `runtime notices changed after planning: ${entry.dir}`);
}

function stageRuntimeManifest(entry, ctx, plan, files, catalogRow) {
  validateRuntimeNotices(entry, ctx, files);
  const manifest = planRuntimeBundle({ root: ctx.appRoot, dir: entry.dir, target: plan.target, identity: entry.onnxruntime, catalogRow, rows: files, io: ctx.fs });
  const dest = path.resolve(ctx.appRoot, entry.dir, "manifest.json");
  const bytes = Buffer.from(`${JSON.stringify(manifest, null, 2)}\n`);
  checkRuntimeBundlePath(ctx.appRoot, entry.dir, ctx.fs);
  const temp = `${dest}.${ctx.pid}.${Math.random().toString(16).slice(2)}.tmp`;
  let created = false;
  try {
    ctx.fs.writeFileSync(temp, bytes, { flag: "wx" });
    created = true;
    ctx.fs.renameSync(temp, dest);
    created = false;
  } finally { if (created) ctx.fs.rmSync(temp, { force: true }); }
  return [{ kind: "runtime-manifest", name: "manifest.json", path: `${entry.dir}/manifest.json`, sha256: sha256Of(bytes), sizeBytes: bytes.length, planSha256: runtimePlanDigest(plan, ctx), externalBin: false }];
}

function currentStageReceipt(plan, ctx, runtimeRows = new Map()) {
  const { fs, appRoot } = ctx;
  try {
    const receiptFile = path.resolve(appRoot, plan.receiptPath);
    const receipt = validateStageSidecarReceipt(JSON.parse(fs.readFileSync(receiptFile, "utf8")), { target: plan.target.triple });
    const planned = plan.entries.filter((entry) => !entry.skipped);
    if (receipt.mode !== undefined && receipt.mode !== plan.mode) return null;
    if (planned.some((entry) => entry.latest)) return null;
    // The receipt records what was staged, not the source it came from: a crate changed since then shipped the old program (MailRight 0.1.1).
    // Cargo, cmake or the entry's own command decides; an unchanged one costs seconds and its file is not rewritten.
    if (planned.some((entry) => ["cargo-bin", "command", "cmake", "resource"].includes(entry.kind))) return null;
    const skipped = plan.entries.filter((entry) => entry.skipped).map((entry) => ({ kind: entry.kind, index: entry.index, platforms: entry.platforms }));
    if (JSON.stringify(skipped) !== JSON.stringify(receipt.skipped ?? [])) return null;
    if (receipt.files.length < planned.length) return null;
    for (const entry of planned) if (typeof entry.name === "string" && ["cargo-bin", "command", "cmake", "prebuilt", "remote"].includes(entry.kind) && !receipt.files.some((file) => file.kind === entry.kind && file.name === entry.name)) return null;
    for (const entry of planned.filter((item) => item.kind === "ffmpeg" && isObject(item.probe))) {
      for (const tool of entry.media.tools) {
        const expectedPath = ffmpegOutput(entry, plan.stageDir, tool, plan.target);
        const matches = receipt.files.filter((file) => file.kind === "ffmpeg" && file.name === tool && file.path === expectedPath);
        if (matches.length !== 1 || matches[0].probePolicySha256 !== ctx.strictProbeDigests.get(entry.index) || matches[0].probe !== (canRunTarget(ctx, plan.target) ? "passed" : "skipped-cross-target")) return null;
      }
    }
    const named = new Set();
    for (const file of receipt.files) {
      const full = path.resolve(appRoot, file.path);
      const meta = fs.statSync(full);
      if (!meta.isFile() || sha256Of(fs.readFileSync(full)) !== file.sha256) return null;
      named.add(full.toLowerCase());
    }
    for (const entry of planned.filter((item) => item.kind === "runtime-manifest")) {
      const manifestRows = receipt.files.filter((file) => file.kind === "runtime-manifest" && file.path === `${entry.dir}/manifest.json`);
      if (manifestRows.length !== 1 || manifestRows[0].planSha256 !== runtimePlanDigest(plan, ctx)) return null;
      const stagedRows = receipt.files.filter((file) => file !== manifestRows[0]);
      validateRuntimeNotices(entry, ctx, stagedRows);
      const expected = planRuntimeBundle({ root: appRoot, dir: entry.dir, target: plan.target, identity: entry.onnxruntime, catalogRow: runtimeRows.get(entry.index), rows: stagedRows, io: fs });
      if (String(fs.readFileSync(path.resolve(appRoot, manifestRows[0].path))) !== `${JSON.stringify(expected, null, 2)}\n`) return null;
    }
    if (plan.wipeStageDir) {
      named.add(receiptFile.toLowerCase());
      const walk = (dir) => fs.readdirSync(dir, { withFileTypes: true }).every((item) => {
        const full = path.join(dir, item.name);
        return item.isDirectory() ? walk(full) : named.has(path.resolve(full).toLowerCase());
      });
      if (!walk(path.resolve(appRoot, plan.stageDir))) return null;
    }
    return receipt;
  } catch { return null; }
}

export function validateStageSidecarReceipt(receipt, expected = {}) {
  const bad = (message) => fail("STAGE_SIDECAR_RECEIPT_INVALID", `stage sidecar receipt: ${message}`);
  if (!isObject(receipt) || receipt.schema !== 1 || receipt.contract !== STAGE_SIDECAR_CONTRACT) bad("unrecognized contract");
  if (!Array.isArray(receipt.files)) bad("no files array");
  for (const file of receipt.files) {
    if (typeof file.name !== "string" || !file.name || typeof file.path !== "string" || !file.path) bad("file without a name or path");
    if (!SHA256.test(file.sha256 ?? "")) bad(`${file.name}.sha256 must be a SHA-256`);
    if (!Number.isSafeInteger(file.sizeBytes) || file.sizeBytes < (file.kind === "resource" ? 0 : 1)) bad(`${file.name}.sizeBytes must be positive`);
    if (file.kind === "native-library" && (typeof file.library !== "string" || !file.library)) bad(`${file.name} has no library`);
    if (file.hostProof !== undefined && file.hostProof !== "never-run") bad(`${file.name}.hostProof must be "never-run"`);
    if (file.companionOf !== undefined && (typeof file.companionOf !== "string" || !file.companionOf)) bad(`${file.name}.companionOf must be a catalog row id`);
  }
  if (new Set(receipt.files.map((file) => file.path)).size !== receipt.files.length) bad("duplicate staged path");
  if (expected.target && receipt.target !== expected.target) bad(`target ${receipt.target} is not ${expected.target}`);
  if (expected.names && JSON.stringify([...expected.names].sort()) !== JSON.stringify(receipt.files.filter((file) => file.externalBin).map((file) => file.name).sort())) bad("externalBin names differ from the configuration");
  return receipt;
}

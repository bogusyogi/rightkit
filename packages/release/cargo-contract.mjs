import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { isInRepoCratePath } from "./in-repo-app.mjs";
import { loadTomlParse, rethrowIfTomlLoadError } from "./toml-parser.mjs";
import { tmpdir } from "node:os";
import path from "node:path";
import { directPlatform, gateNoBroker, linuxBrokerDeclared, managedRuntimeClient, runCargoSync } from "./managed-cargo.mjs";

const SKIP_DIRECTORIES = new Set([".audit", ".cache", ".git", ".claude", ".right-release", ".worktrees", "node_modules", "target", "vendor"]);
const CRATES_IO_SOURCES = new Set([
  "registry+https://github.com/rust-lang/crates.io-index",
  "registry+https://index.crates.io/",
]);
const CACHE_V2_ENVIRONMENT = ["CARGO_HOME", "CARGO_TARGET_DIR", "RUSTC_WRAPPER", "SCCACHE_DIR", "SCCACHE_BASEDIRS", "RIGHT_RELEASE_CACHE_OWNER"];

export function managedCargoShimOnPath(env = process.env, platform = process.platform, exists = existsSync) {
  if (directPlatform(platform)) return false;
  const pathApi = platform === "win32" ? path.win32 : path.posix;
  const delimiter = platform === "win32" ? ";" : ":";
  const extensions = platform === "win32"
    ? String(env.PATHEXT ?? ".COM;.EXE;.BAT;.CMD").split(";").filter(Boolean)
    : [""];
  for (const directory of String(env.PATH ?? "").split(delimiter).filter(Boolean)) {
    for (const extension of extensions) {
      const candidate = pathApi.join(directory, `cargo${extension.toLowerCase()}`);
      if (!exists(candidate)) continue;
      return /(?:^|\/)(?:\.rightkit-managed|\.rustright|rightkitmanagedagent|rightkit\/build-control|rustright\/build-control)\/agent-bin\/cargo(?:\.[^/]*)?$/i
        .test(candidate.replaceAll("\\", "/"));
    }
  }
  return false;
}

export function brokerManagedHost(env = process.env, platform = process.platform, exists = existsSync) {
  if (gateNoBroker(env)) return false;
  if (directPlatform(platform)) return linuxBrokerDeclared(env, platform);
  return Boolean(managedRuntimeClient(env, platform, exists)) || Boolean(env.RUSTRIGHT_BUILD_BROKER_SOCKET || env.RIGHTKIT_BUILD_BROKER_SOCKET) || managedCargoShimOnPath(env, platform, exists);
}

export function isolatedCargoMetadataEnv(cargoHome, env = process.env, platform = process.platform, exists = existsSync) {
  const metadataEnv = { ...env };
  for (const name of CACHE_V2_ENVIRONMENT) delete metadataEnv[name];
  if (brokerManagedHost(metadataEnv, platform, exists)) return metadataEnv;
  return { ...metadataEnv, CARGO_HOME: cargoHome };
}

export function cargoExecutable(platform = process.platform) {
  return "cargo";
}

export function cargoArguments(args, platform = process.platform) {
  return args;
}

export function validateRightKitCargoContract(root, publishedVersions, label = path.basename(root), { inRepo = null } = {}) {
  const scanRoot = path.resolve(root);
  const boundary = findRepositoryRoot(scanRoot);
  const published = publishedVersions instanceof Map
    ? publishedVersions
    : new Map(Object.entries(publishedVersions ?? {}));
  const manifests = findCargoManifests(scanRoot);
  const cargoHome = mkdtempSync(path.join(tmpdir(), "rightkit-cargo-home-"));
  try {
    for (const manifestPath of manifests) {
      const manifestLabel = path.relative(boundary, manifestPath) || "Cargo.toml";
      assertNoRightKitCargoOverrides(manifestPath, boundary, `${label}/${manifestLabel}`);
      const dependencies = readCargoManifestDependencies(manifestPath, cargoHome, `${label}/${manifestLabel}`);
      assertPublishedRightKitCargoDependencies(dependencies, published, `${label}/${manifestLabel}`, { inRepo, manifestDir: path.dirname(manifestPath) });
    }
  } finally {
    rmSync(cargoHome, { recursive: true, force: true });
  }
  return manifests.length;
}

// RightKit crates that are never published (`publish = false`): their one source is this repository at a version tag, as for RightKitSwift.
export const UNPUBLISHED_CRATES = Object.freeze(["rightkit-mesh-ffi"]);
export const isRightKitTag = (source) => /^git\+https:\/\/github\.com\/bogusyogi\/rightkit\?tag=\d+\.\d+\.\d+$/.test(source ?? "");

export function assertPublishedRightKitCargoDependencies(dependencies, published, label, { inRepo = null, manifestDir = null } = {}) {
  let checked = 0;
  for (const dependency of dependencies.filter(({ name }) => name.startsWith("rightkit-"))) {
    if (dependency.path && !published.has(dependency.name)) continue;
    // RightKit's own test app takes the crates of its checkout by path (in-repo-app.mjs); a seal made from them is a test seal.
    if (dependency.path && isInRepoCratePath(inRepo, { name: dependency.name, cratePath: manifestDir ? path.resolve(manifestDir, dependency.path) : dependency.path })) continue;
    checked += 1;
    if (UNPUBLISHED_CRATES.includes(dependency.name) && !dependency.path && isRightKitTag(dependency.source)) continue;
    const configured = published.get(dependency.name);
    if (!configured) throw new Error(`${label} ${dependency.name} is not a published RightKit crate`);
    const allowed = configured instanceof Set ? configured : new Set(Array.isArray(configured) ? configured : [configured]);
    const exactVersions = new Set([...allowed].map((version) => `=${version}`));
    if (!CRATES_IO_SOURCES.has(dependency.source) || dependency.path || dependency.registry || !exactVersions.has(dependency.req)) {
      throw new Error(`${label} ${dependency.name} must use exact crates.io versions (${[...exactVersions].join(" or ")})${dependency.req && !exactVersions.has(dependency.req) && /^=\d/.test(dependency.req) ? `; ${dependency.req} is not among them: the accepted versions are the bundled feed plus the versions your Cargo.lock proves against crates.io, so if you just bumped the pin, refresh Cargo.lock so it locks ${dependency.req.slice(1)}` : ""}`);
    }
  }
  return checked;
}

export function assertNoRightKitCargoOverrides(manifestPath, repoRoot, label) {
  const boundary = path.resolve(repoRoot);
  const manifest = path.resolve(manifestPath);
  assertInsideBoundary(manifest, boundary);
  assertNoRightKitOverrides(readToml(manifest, label), label, path.relative(boundary, manifest) || "Cargo.toml");

  for (const configPath of findRepoCargoConfigs(path.dirname(manifest), boundary)) {
    const source = path.relative(boundary, configPath);
    const parsed = readToml(configPath, source);
    assertNoRightKitOverrides(parsed, label, source);
    const cratesIo = parsed.source?.["crates-io"];
    if (cratesIo && typeof cratesIo === "object"
      && ["replace-with", "directory", "git", "registry", "local-registry"].some((key) => key in cratesIo)) {
      throw new Error(`${label} has forbidden crates.io source replacement in ${source}`);
    }
  }
}

function readCargoManifestDependencies(manifestPath, cargoHome, label) {
  const result = runCargoSync(
    cargoArguments(["metadata", "--no-deps", "--offline", "--format-version", "1", "--manifest-path", manifestPath]),
    {
      cwd: path.dirname(manifestPath),
      encoding: "utf8",
      env: isolatedCargoMetadataEnv(cargoHome),
      windowsHide: true,
    },
  );
  if (result.error) {
    throw new Error(`${label} could not launch ${cargoExecutable()} to read Cargo metadata: ${result.error.message}`);
  }
  if (result.status !== 0) {
    throw new Error(`${label} Cargo metadata rejected manifest; RightKit dependencies must use exact crates.io versions: ${String(result.stderr ?? "").trim()}`);
  }
  const metadata = JSON.parse(result.stdout);
  const expectedPath = path.resolve(manifestPath).toLowerCase();
  const pkg = metadata.packages.find(({ manifest_path: candidate }) => path.resolve(candidate).toLowerCase() === expectedPath);
  if (!pkg && path.resolve(metadata.workspace_root, "Cargo.toml").toLowerCase() === expectedPath) return [];
  if (!pkg) throw new Error(`${label} was not returned by Cargo metadata`);
  return pkg.dependencies;
}

function assertNoRightKitOverrides(parsed, label, source) {
  for (const overrides of Object.values(parsed.patch ?? {})) {
    if (!overrides || typeof overrides !== "object" || Array.isArray(overrides)) continue;
    for (const [name, specifier] of Object.entries(overrides)) {
      const packageName = typeof specifier === "object" && specifier ? specifier.package : undefined;
      if (name.startsWith("rightkit-") || packageName?.startsWith("rightkit-")) {
        throw new Error(`${label} has forbidden RightKit Cargo override ${name} in ${source}`);
      }
    }
  }
  for (const [name, specifier] of Object.entries(parsed.replace ?? {})) {
    const packageName = typeof specifier === "object" && specifier ? specifier.package : undefined;
    if (name.split(":", 1)[0].startsWith("rightkit-") || packageName?.startsWith("rightkit-")) {
      throw new Error(`${label} has forbidden RightKit Cargo override ${name} in ${source}`);
    }
  }
}

function readToml(file, label) {
  let text;
  try {
    text = readFileSync(file, "utf8");
  } catch (error) {
    throw new Error(`${label} could not be read: ${error.message}`);
  }
  try {
    return loadTomlParse()(text);
  } catch (error) {
    rethrowIfTomlLoadError(error);
    throw new Error(`${label} is not valid TOML: ${error.message}`);
  }
}

export function isExcludedScanDirectory(name, parentName = "") {
  if (SKIP_DIRECTORIES.has(name) || name === ".build") return true;
  if (/probe\d*$/i.test(name) || name === "tmp") return true;
  return name === "handoffs" && parentName === "tasks";
}

export function findCargoManifests(root) {
  const found = [];
  const visit = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (entry.isDirectory() && isExcludedScanDirectory(entry.name, path.basename(dir))) continue;
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) visit(full);
      else if (entry.isFile() && entry.name === "Cargo.toml") found.push(full);
    }
  };
  visit(root);
  return found;
}

function findRepoCargoConfigs(start, repoRoot) {
  const boundary = path.resolve(repoRoot);
  let current = path.resolve(start);
  assertInsideBoundary(current, boundary);
  const configs = [];
  while (true) {
    for (const filename of ["config", "config.toml"]) {
      const candidate = path.join(current, ".cargo", filename);
      if (existsSync(candidate)) configs.push(candidate);
    }
    if (current.toLowerCase() === boundary.toLowerCase()) break;
    current = path.dirname(current);
  }
  return configs;
}

function assertInsideBoundary(candidate, boundary) {
  const relative = path.relative(boundary, candidate);
  if (relative !== "" && (relative.startsWith("..") || path.isAbsolute(relative))) {
    throw new Error(`${candidate} is outside ${boundary}`);
  }
}

function findRepositoryRoot(start) {
  const original = path.resolve(start);
  let current = original;
  while (true) {
    if (existsSync(path.join(current, ".git"))) return current;
    const parent = path.dirname(current);
    if (parent === current) return original;
    current = parent;
  }
}

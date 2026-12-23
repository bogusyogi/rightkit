import { existsSync, readFileSync, statSync } from "node:fs";
import path from "node:path";

export const OWNERSHIP_SCOPE_ALWAYS = ".rightkit";

export function normalizeScopeRoots(roots, { repoRoot, label = "ownershipScope" } = {}) {
  if (!Array.isArray(roots)) throw new Error(`${label} must be an array of repository-relative directories`);
  const out = new Set();
  for (const raw of roots) {
    if (typeof raw !== "string" || !raw.trim()) throw new Error(`${label} entries must be non-empty strings`);
    const slashed = raw.replaceAll("\\", "/");
    if (path.posix.isAbsolute(slashed) || path.win32.isAbsolute(raw) || /^[A-Za-z]:/.test(slashed)) throw new Error(`${label} entry ${raw} must be repository-relative, not absolute`);
    const normal = path.posix.normalize(slashed).replace(/\/+$/, "");
    if (normal === ".." || normal.startsWith("../")) throw new Error(`${label} entry ${raw} escapes the repository`);
    if (normal === "." || normal === "") throw new Error(`${label} entry ${raw} is the whole repository; omit the scope instead`);
    if (repoRoot) {
      const absolute = path.join(repoRoot, ...normal.split("/"));
      let directory = false;
      try { directory = existsSync(absolute) && statSync(absolute).isDirectory(); } catch { directory = false; }
      if (!directory) throw new Error(`${label} entry ${raw} is not an existing directory in the repository`);
    }
    out.add(normal);
  }
  return [...out];
}

export function projectYmlLocalPackagePaths(text) {
  const lines = String(text).split(/\r?\n/);
  const paths = [];
  let inPackages = false;
  for (const line of lines) {
    if (/^\s*(#.*)?$/.test(line)) continue;
    if (/^\S/.test(line)) { inPackages = /^packages:\s*(#.*)?$/.test(line); continue; }
    if (!inPackages) continue;
    const match = /(?:^|[\s{,])path:\s*(?:"([^"]*)"|'([^']*)'|([^\s,}#]+))/.exec(line);
    if (match) paths.push(match[1] ?? match[2] ?? match[3]);
  }
  return paths;
}

export function iosOwnershipScope({ repoRoot, appRoot, target, nativeAssembly }) {
  const spec = target?.recipe?.kind === "iosPackage" ? target.recipe.spec : target?.iosPackage;
  if (!spec || typeof spec !== "object") return null;
  const toRepo = (absolute) => {
    const relative = path.relative(repoRoot, absolute).split(path.sep).join("/");
    if (relative === ".." || relative.startsWith("../") || path.isAbsolute(relative)) throw new Error(`ios ownership scope: ${absolute} is outside the repository`);
    return relative || ".";
  };
  const specFile = spec.projectSpec ?? spec.project;
  if (typeof specFile !== "string") throw new Error("ios ownership scope: iosPackage.project or projectSpec is required");
  const sourceRoot = path.resolve(appRoot, spec.projectRoot ?? ".");
  const specDir = path.resolve(sourceRoot, path.posix.dirname(specFile.replaceAll("\\", "/")));
  const roots = [];
  const projectDir = toRepo(specDir);
  if (projectDir === ".") throw new Error("ios ownership scope: the Xcode project sits at the repository root, so there is no narrower scope; declare the project in a subdirectory");
  roots.push(projectDir);
  if (spec.projectSpec) {
    const ymlPath = path.resolve(sourceRoot, spec.projectSpec);
    if (existsSync(ymlPath)) {
      for (const local of projectYmlLocalPackagePaths(readFileSync(ymlPath, "utf8"))) roots.push(toRepo(path.resolve(specDir, local)));
    }
  }
  const native = nativeAssembly && typeof nativeAssembly === "object" ? nativeAssembly : null;
  const nativeDirs = [native?.workspaceRoot ?? native?.cargoWorkspaceRoot, (native?.cargoManifest ?? native?.manifest) ? path.dirname(native.cargoManifest ?? native.manifest) : undefined].filter((value) => typeof value === "string" && value);
  for (const dir of nativeDirs) {
    const nativeRoot = toRepo(path.resolve(appRoot, dir));
    if (nativeRoot !== ".") roots.push(nativeRoot);
  }
  const extra = target.ownershipScope;
  if (extra !== undefined) roots.push(...normalizeScopeRoots(extra, { repoRoot, label: "targets.ios.ownershipScope" }));
  const checked = normalizeScopeRoots(roots.filter((root) => root !== OWNERSHIP_SCOPE_ALWAYS), { repoRoot, label: "ios ownership scope" });
  return [...new Set([...checked, OWNERSHIP_SCOPE_ALWAYS])].sort();
}

export function preflightOwnershipScope({ repoRoot, appRoot, platform, target, nativeAssembly }) {
  return platform === "ios" ? iosOwnershipScope({ repoRoot, appRoot, target, nativeAssembly }) : null;
}

export function inOwnershipScope(scope, rel) {
  if (!scope) return true;
  return scope.some((root) => rel === root || rel.startsWith(`${root}/`));
}

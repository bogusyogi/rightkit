import { existsSync } from "node:fs";
import path from "node:path";

export const PROJECT_TYPES = Object.freeze(["tauri", "cargo", "swiftpm"]);

export function resolveProjectType({ appRoot, config = {}, target = {}, exists = existsSync } = {}) {
  const explicit = target.projectType ?? config.projectType;
  if (explicit !== undefined) {
    if (!PROJECT_TYPES.includes(explicit)) throw Object.assign(new Error(`projectType must be one of ${PROJECT_TYPES.join(", ")}; got ${explicit}`), { code: "PROJECT_TYPE_INVALID" });
    return explicit;
  }
  if (appRoot) {
    const roots = [appRoot, path.resolve(appRoot, config.workdir ?? ".")];
    const hasSwift = roots.some((r) => exists(path.join(r, "Package.swift")));
    const hasCargo = roots.some((r) => exists(path.join(r, "Cargo.toml")) || exists(path.join(r, "src-tauri", "Cargo.toml")));
    if (hasSwift && !hasCargo) return "swiftpm";
  }
  return "tauri";
}

export const isSwiftProject = (projectType) => projectType === "swiftpm";

export function requiredBuildExecutables({ projectType, packageManager = "pnpm", usesPackageManager = true, usesCargo = true } = {}) {
  if (!usesCargo && !isSwiftProject(projectType)) return ["git", ...(usesPackageManager && packageManager ? [packageManager] : [])];
  if (isSwiftProject(projectType)) return ["git", "swift", ...(usesPackageManager && packageManager ? [packageManager] : [])];
  return ["git", packageManager, "cargo", "rustc"];
}

export function targetUsesMsix(target) {
  return Boolean(target?.msix) || target?.signingContract === "windows-msix-signed-v1";
}

export const packageCommandOptional = (target, projectType, { expanded = false } = {}) => targetUsesMsix(target) || Boolean(target?.winPackage || target?.macPackage) || (expanded && target?.recipe?.kind === "macPackage") || (projectType === "swiftpm" && Boolean(target?.prePackage?.cmd));

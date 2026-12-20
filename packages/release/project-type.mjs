import { existsSync } from "node:fs";
import path from "node:path";

export const PROJECT_TYPES = Object.freeze(["tauri", "cargo", "swiftpm", "go"]);

export function resolveProjectType({ appRoot, config = {}, target = {}, exists = existsSync } = {}) {
  const roots = appRoot ? [appRoot, path.resolve(appRoot, config.workdir ?? ".")] : [];
  const hasCargo = () => roots.some((r) => exists(path.join(r, "Cargo.toml")) || exists(path.join(r, "src-tauri", "Cargo.toml")));
  const explicit = target.projectType ?? config.projectType;
  if (explicit !== undefined) {
    if (!PROJECT_TYPES.includes(explicit)) throw Object.assign(new Error(`projectType must be one of ${PROJECT_TYPES.join(", ")}; got ${explicit}`), { code: "PROJECT_TYPE_INVALID" });
    if (explicit === "go" && hasCargo()) throw new Error("a Go-only release cannot declare a Cargo manifest");
    return explicit;
  }
  if (appRoot) {
    const hasSwift = roots.some((r) => exists(path.join(r, "Package.swift")));
    const cargo = hasCargo();
    if (hasSwift && !cargo) return "swiftpm";
    // A stale explicit Cargo declaration must still be diagnosed, even beside a Go module.
    if (!cargo && !config.nativeAssembly?.cargoManifest && !config.nativeAssembly?.manifest && !target.cargoManifest &&
        !target.iosPackage && target.recipe?.kind !== "iosPackage" && exists(path.join(appRoot, "go.mod"))) return "go";
  }
  return "tauri";
}

export const isSwiftProject = (projectType) => projectType === "swiftpm";

export function requiredBuildExecutables({ projectType, packageManager = "pnpm", usesPackageManager = true, usesCargo = true, signOnly = false } = {}) {
  if (signOnly) return ["git", ...(usesPackageManager && packageManager ? [packageManager] : [])];
  if (projectType === "go") return ["git", "go", packageManager];
  if (!usesCargo && !isSwiftProject(projectType)) return ["git", ...(usesPackageManager && packageManager ? [packageManager] : [])];
  if (isSwiftProject(projectType)) return ["git", "swift", ...(usesPackageManager && packageManager ? [packageManager] : [])];
  return ["git", packageManager, "cargo", "rustc"];
}

export function targetUsesMsix(target) {
  return Boolean(target?.msix) || target?.signingContract === "windows-msix-signed-v1";
}

export const packageCommandOptional = (target, projectType, { expanded = false } = {}) => targetUsesMsix(target) || Boolean(target?.winPackage || target?.macPackage) || (expanded && target?.recipe?.kind === "macPackage") || (projectType === "swiftpm" && Boolean(target?.prePackage?.cmd));

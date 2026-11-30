import { existsSync } from "node:fs";
import { delimiter, dirname, join } from "node:path";

export function signingEnv(environment, env) {
  const azDir = dirnameOfFirstExisting(azureCliCandidates(env));
  const pathKey = Object.keys(environment).find((key) => key.toLowerCase() === "path") ?? "PATH";
  const basePath = env("PATH") || environment[pathKey] || "";
  return { ...environment, [pathKey]: [azDir, basePath].filter(Boolean).join(delimiter) };
}

export function azureCliCandidates(env) {
  return [
    join(env("LOCALAPPDATA") || "", "AzureCLI", "bin", "az.cmd"),
    join(env("ProgramFiles(x86)") || "C:\\Program Files (x86)", "Microsoft SDKs", "Azure", "CLI2", "wbin", "az.cmd"),
    join(env("ProgramFiles") || "C:\\Program Files", "Microsoft SDKs", "Azure", "CLI2", "wbin", "az.cmd"),
  ];
}

function dirnameOfFirstExisting(candidates) {
  const found = candidates.find((candidate) => candidate && existsSync(candidate));
  return found ? dirname(found) : null;
}

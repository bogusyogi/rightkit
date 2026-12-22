#!/usr/bin/env node
// right-release before-compile: everything `build-app` refuses from committed files and the registries, asked before anything compiles.
// It signs, builds and changes nothing; the gate runs it in preflight.
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { formatAdmission, runAdmission } from "./admission.mjs";
import { invokedDirectly } from "./invoked-directly.mjs";
import { preflightOwnershipScope } from "./ownership-scope.mjs";
import { PREFLIGHT_FAIL, ownershipCheck } from "./preflight.mjs";
import { defaultReleaseConfigFile, importReleaseConfig } from "./release-config.mjs";
import { gitRootOf, resolveReleaseSource, sourceRootOf } from "./release-source-identity.mjs";
import { RightKitRegistryError, prepareRightKitResolution, rightKitLockInventory } from "./rightkit-registry-resolver.mjs";

const TOOL_ROOT = path.dirname(fileURLToPath(import.meta.url));
const shipped = (name) => JSON.parse(readFileSync(path.join(TOOL_ROOT, name), "utf8"));

export async function beforeCompile({ cwd = process.cwd(), configName = defaultReleaseConfigFile(), platform, registry = prepareRightKitResolution, ownership = ownershipCheck }) {
  const configPath = path.resolve(cwd, configName);
  const root = path.dirname(configPath);
  const releaseSource = resolveReleaseSource({ cwd: root });
  const repoRoot = gitRootOf(releaseSource);
  const sourceRoot = sourceRootOf(releaseSource);
  const config = await importReleaseConfig(configPath);
  let unreachable = null;
  const result = await runAdmission({
    root, repoRoot: sourceRoot, releaseSource, configPath, config, platform, commit: releaseSource.commit, tiers: ["files", "network"],
    registry: async (ctx) => {
      const inputs = ctx.buildInputs();
      if (!inputs.ok) return undefined;
      try {
        return await registry({
          root,
          extraLocks: rightKitLockInventory({ requiredInputs: inputs.value.requiredInputs, cargoLockPaths: inputs.value.cargoLockPaths, nativeLayout: inputs.value.nativeLayout, config, root }),
          versions: shipped("rightkit-versions.json"), ownership: shipped("rightkit-ownership.json"), releaseVersion: shipped("package.json").version, admission: true, cacheDir: "",
        });
      } catch (error) {
        // No answer is not a refusal: the build asks again.
        if (error instanceof RightKitRegistryError && error.recoverable) { unreachable = error.message; return undefined; }
        throw error;
      }
    },
  });
  const problems = result.findings.map((f) => `${f.row}: ${f.detail}`);
  let scope = null;
  try { scope = preflightOwnershipScope({ repoRoot: sourceRoot, appRoot: root, platform, target: config.targets?.[platform], nativeAssembly: config.nativeAssembly }); }
  catch (error) { problems.push(`ownership: ${error.message}`); }
  const owned = ownership(repoRoot, { scope });
  if (owned.status === PREFLIGHT_FAIL) problems.push(`ownership: ${owned.detail}; ${owned.fix ?? ""}`);
  return { problems, lines: [...formatAdmission(result), ...(unreachable ? [`  the registries gave no answer, so the build asks them: ${unreachable}`] : []), `  ownership: ${owned.detail}`] };
}

if (invokedDirectly(import.meta.url)) {
  const args = process.argv.slice(2);
  const options = { platform: process.platform === "win32" ? "win" : "mac" };
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === "--platform") options.platform = args[++i];
    else if (args[i] === "--config") options.configName = args[++i];
    else { console.error(`usage: right-release before-compile [--platform mac|win] [--config FILE]; unknown: ${args[i]}`); process.exit(2); }
  }
  try {
    const { problems, lines } = await beforeCompile(options);
    for (const line of lines) console.log(line);
    for (const problem of problems) console.error(`right-release before-compile: ${problem}`);
    process.exitCode = problems.length ? 1 : 0;
  } catch (error) { console.error(`right-release before-compile: ${error.message}`); process.exitCode = 1; }
}

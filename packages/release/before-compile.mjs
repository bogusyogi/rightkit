#!/usr/bin/env node
// right-release before-compile: everything `build-app` refuses from committed files and the registries, asked before anything compiles.
// It signs, builds and changes nothing; the gate runs it in preflight.
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { formatAdmission, runAdmission } from "./admission.mjs";
import { BUILD_REFUSES, runAppCheck } from "./app-check.mjs";
import { sealedElsewhere, sealedSets } from "./early-checks.mjs";
import { invokedDirectly } from "./invoked-directly.mjs";
import { preflightOwnershipScope } from "./ownership-scope.mjs";
import { PREFLIGHT_FAIL, collectReleasePreflight, ownershipCheck } from "./preflight.mjs";
import { ArtifactPathError, assertSplitCommandPaths, releaseCommandSteps, splitArtifactContext } from "./release-artifact-path.mjs";
import { defaultReleaseConfigFile, importReleaseConfig } from "./release-config.mjs";
import { gitRootOf, resolveReleaseSource, sourceRootOf } from "./release-source-identity.mjs";
import { resolveReleaseBuildInputs } from "./release-invocation.mjs";
import { RightKitRegistryError, prepareRightKitResolution, rightKitLockInventory } from "./rightkit-registry-resolver.mjs";
import { lockfileDigestsForBuild } from "./sealed-file-binding.mjs";
import { isSplitTarget } from "./sign-half.mjs";

const TOOL_ROOT = path.dirname(fileURLToPath(import.meta.url));
const shipped = (name) => JSON.parse(readFileSync(path.join(TOOL_ROOT, name), "utf8"));

export async function beforeCompile({ cwd = process.cwd(), configName = defaultReleaseConfigFile(), platform, registry = prepareRightKitResolution, ownership = ownershipCheck, machine = collectReleasePreflight, tiers = ["files", "network", "host"] }) {
  const configPath = path.resolve(cwd, configName);
  const root = path.dirname(configPath);
  const releaseSource = resolveReleaseSource({ cwd: root });
  const repoRoot = gitRootOf(releaseSource);
  const sourceRoot = sourceRootOf(releaseSource);
  const config = await importReleaseConfig(configPath);
  let unreachable = null;
  const result = await runAdmission({
    root, repoRoot: sourceRoot, releaseSource, configPath, config, platform, commit: releaseSource.commit, tiers, mode: "doctor",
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
  // What is sealed is copied file by file: a folder of Tauri's bundle named here was found after the whole build was signed (CodeRight).
  for (const artifact of config.targets?.[platform]?.artifacts ?? []) {
    const file = typeof artifact === "string" ? artifact : artifact?.file;
    if (typeof file === "string" && (/[\\/]$/.test(file) || /(^|[\\/])(bundle|nsis|msi|dmg|macos|deb|rpm|appimage)$/i.test(file))) problems.push(`artifacts: targets.${platform}.artifacts names the folder ${file}. fix: name each file in it, or leave it out when installer.artifacts already names the installer`);
  }
  // What `build-app` and `package` ask of this machine and of the lockfiles: disk, signing tools, the updater's key, files planted in the
  // target folder, a lockfile whose bytes are not the commit's (CRLF on Windows). Each was refused after the compile.
  try {
    const target = config.targets?.[platform];
    let inputs = {}; // what cannot be resolved is named by the build-inputs row already
    try { inputs = resolveReleaseBuildInputs({ repoRoot: sourceRoot, appRoot: root, configPath, config, target }); } catch {}
    const { nativeLayout = null, cargoLockPaths: pinnedCargoLocks = [] } = inputs;
    let artifactPaths = null;
    if (nativeLayout && isSplitTarget(platform, config)) {
      artifactPaths = splitArtifactContext({ cwd: root, nativeLayout, config, target, snapshotRoot: sourceRoot, resolve: false, env: { ...process.env, RK_GATE_CHECKOUT: repoRoot } });
      try { assertSplitCommandPaths(releaseCommandSteps({ target, config, root }), artifactPaths); } catch (error) { if (!(error instanceof ArtifactPathError)) throw error; problems.push(`target: ${error.message}`); }
    }
    for (const row of machine({ config, configPath, appRoot: root, repoRoot, platform, nativeLayout, pinnedCargoLocks, artifactPaths, ownership: false, commit: releaseSource.commit })) {
      if (row.status === PREFLIGHT_FAIL && row.name !== "version") problems.push(`${row.name}: ${row.detail}${row.fix ? ` fix: ${row.fix}` : ""}`);
    }
  } catch (error) { problems.push(`preflight: ${error.message}`); }
  try { lockfileDigestsForBuild({ repoRoot, sourceRoot, commit: releaseSource.commit }); } catch (error) {
    if (error.code !== "RK_LOCKFILE_DRIFT") throw error;
    problems.push(`lockfile: ${error.message}. fix: check the file out as the commit has it (a "text eol=lf" line in .gitattributes for it), or commit the change`);
  }
  let scope = null;
  try { scope = preflightOwnershipScope({ repoRoot: sourceRoot, appRoot: root, platform, target: config.targets?.[platform], nativeAssembly: config.nativeAssembly }); }
  catch (error) { problems.push(`ownership: ${error.message}`); }
  // The config as it loads, not its text: MailRight and RightPass take the version from another file, so the text search below found none and
  // their locked version was refused only after the whole build.
  const file = path.relative(repoRoot, configPath).split(path.sep).join("/");
  for (const base of new Set([repoRoot, root])) problems.push(...sealedElsewhere({ sets: sealedSets(base), file, app: config.app, version: config.version, commit: releaseSource.commit }).map((f) => `version-already-sealed: ${f.problem} fix: ${f.fix}`));
  const rules = runAppCheck({ repo: repoRoot, commit: releaseSource.commit, only: BUILD_REFUSES.filter((id) => id !== "version-already-sealed"), refuse: BUILD_REFUSES, label: "before-compile" });
  if (rules.exitCode === 2) problems.push(rules.errText);
  problems.push(...rules.findings.map((f) => `${f.rule ?? f.id}: ${f.problem} fix: ${f.fix}`));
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

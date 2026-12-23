#!/usr/bin/env node
// right-release before-compile: everything `build-app` refuses from committed files and the registries, asked before anything compiles.
// It signs, builds and changes nothing; the gate runs it in preflight.
import { realpathSync } from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { fileURLToPath } from "node:url";
import { BUILD_REFUSES, COMPILE_TIER_IDS, runAppCheck } from "./app-check.mjs";
import { sealedElsewhere, sealedSets } from "./early-checks.mjs";
import { invokedDirectly } from "./invoked-directly.mjs";
import { defaultReleaseConfigFile, importReleaseConfig } from "./release-config.mjs";
import { gitRootOf, resolveReleaseSource, sourceRootOf } from "./release-source-identity.mjs";
import { lockfileDigestsForBuild } from "./sealed-file-binding.mjs";

const TOOL_ROOT = path.dirname(fileURLToPath(import.meta.url));

// The release worker's own checks, asked with its own code, so no second list of them can fall behind: files, registries, ownership, legal
// documents, the machine's tools, signing, credentials and disk, the app's declared checks, and the gates the build runs on the source.
function askWorker({ root, configPath, platform }) {
  const asked = spawnSync(process.execPath, [path.join(TOOL_ROOT, "release.mjs"), "--before-compile", "--platform", platform, "--config", configPath], { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024, windowsHide: true });
  return { status: asked.status, output: `${asked.stdout ?? ""}${asked.stderr ?? ""}${asked.error ? asked.error.message : ""}` };
}
export async function beforeCompile({ cwd = process.cwd(), configName = defaultReleaseConfigFile(), platform, worker = askWorker }) {
  const configPath = path.resolve(cwd, configName);
  const root = path.dirname(configPath);
  const releaseSource = resolveReleaseSource({ cwd: root });
  const repoRoot = gitRootOf(releaseSource);
  const sourceRoot = sourceRootOf(releaseSource);
  const config = await importReleaseConfig(configPath);
  const problems = [];
  // What is sealed is copied file by file: a folder of Tauri's bundle named here was found after the whole build was signed (CodeRight).
  for (const artifact of config.targets?.[platform]?.artifacts ?? []) {
    const file = typeof artifact === "string" ? artifact : artifact?.file;
    if (typeof file === "string" && (/[\\/]$/.test(file) || /(^|[\\/])(bundle|nsis|msi|dmg|macos|deb|rpm|appimage)$/i.test(file))) problems.push(`artifacts: targets.${platform}.artifacts names the folder ${file}. fix: name each file in it, or leave it out when installer.artifacts already names the installer`);
  }
  // A lockfile whose bytes are not the commit's (CRLF on Windows) was refused after the last compile.
  try { lockfileDigestsForBuild({ repoRoot, sourceRoot, commit: releaseSource.commit }); } catch (error) {
    if (error.code !== "RK_LOCKFILE_DRIFT") throw error;
    problems.push(`lockfile: ${error.message}. fix: check the file out as the commit has it (a "text eol=lf" line in .gitattributes for it), or commit the change`);
  }
  // The config as it loads, not its text: MailRight and RightPass take the version from another file, so the text search below found none and
  // their locked version was refused only after the whole build.
  const file = path.relative(repoRoot, configPath).split(path.sep).join("/");
  // One folder can have two names (a Windows short name, a macOS link): its sealed sets are read once.
  for (const base of new Set([repoRoot, root].map((folder) => realpathSync.native(folder)))) problems.push(...sealedElsewhere({ sets: sealedSets(base), file, app: config.app, version: config.version, commit: releaseSource.commit }).map((f) => `version-already-sealed: ${f.problem} fix: ${f.fix}`));
  // Every rule `package` asks, by its own list. Only the four a build refuses were asked here: Prana's 155 and RightPass's two findings came after
  // the whole build. The version is asked above, from the config as it loads.
  const rules = runAppCheck({ repo: repoRoot, commit: releaseSource.commit, only: [...COMPILE_TIER_IDS].filter((id) => id !== "version-already-sealed"), tier: "compile", refuse: BUILD_REFUSES, label: "before-compile" });
  if (rules.exitCode === 2) problems.push(rules.errText);
  problems.push(...rules.findings.map((f) => `${f.rule ?? f.id}: ${f.problem} fix: ${f.fix}`));
  const { status, output } = worker({ root, configPath, platform });
  if (status !== 0) problems.push("the build would refuse what the lines above name");
  return { problems, output };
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
    const { problems, output } = await beforeCompile(options);
    process.stdout.write(output);
    for (const problem of problems) console.error(`right-release before-compile: ${problem}`);
    process.exitCode = problems.length ? 1 : 0;
  } catch (error) { console.error(`right-release before-compile: ${error.message}`); process.exitCode = 1; }
}

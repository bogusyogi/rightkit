#!/usr/bin/env node
// Preflight: the checks of RightKit's own source that only read files. No network, no compile, no broker. `gate preflight` runs it through
// scripts/ci/gate-preflight.mjs before every build, and ci.yml's plan job runs it before native shards. Each rule in RULES says at its
// function why it exists; `--list` prints them. A FAIL line says what to change. docs/PIPELINE-ARCHITECTURE.md, step 1.
//
// The rules come from this checkout's scripts; the content is the commit being checked.
//
// Usage: node scripts/preflight.mjs [--repo <dir>] [--commit <rev> | --worktree] [--only <rule,...>] [--list]
//   --repo <dir>    the repository to check (default: this checkout)
//   --commit <rev>  the commit to check (default HEAD), exported with git: an uncommitted fix is not what is pushed
//   --worktree      check what a compile would see instead: tracked and untracked, non-ignored files as they are on disk
// Exit 0: every rule passed. 1: at least one FAIL. 2: preflight itself could not run.
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { breakingVersionProblems } from "./ci/breaking-version.mjs";
import { buildScriptScopeProblems } from "./ci/build-script-scope.mjs";
import { repeatedGateTables } from "./ci/gate-tables.mjs";
import { layerBoundaries } from "./ci/layer-reach.mjs";
import { missingLockEdges } from "./ci/lock-edges.mjs";
import { packedIncludeProblems } from "./ci/packed-includes.mjs";
import { frozenContentProblems, isOwnTestFile, moduleParents, publishedVersions } from "./ci/published-contents.mjs";
import { frozenManifestProblems, packageIdentity } from "./ci/published-manifest.mjs";
import { releaseSwitchReadProblems } from "./ci/release-switch-reads.mjs";
import { withKeptReads } from "./ci/run-files.mjs";
import { ffmpegReleaseEscape, fileUrls, lintWaiversAdded, qaPlatform, scenarioSkip, speechLink, testHarness } from "./ci/source-rules.mjs";
import { repositorySecrets } from "./ci/secret-scan.mjs";
import { exportCommit, exportWorktree, gitEnv, listCommitFiles, readJson, readObjects, readText, resolveCommit } from "./ci/source-tree.mjs";
import { loadTomlParse } from "./ci/toml-parser.mjs";
import { engineRecordStore, suiteKeyLiteral, suiteUpdaterKey } from "./ci/trust-roots.mjs";
import { ungatedPackages, unrunNodeTests } from "./ci/unrun-node-tests.mjs";
import { regressionProblems } from "./ci/regressions-hold.mjs";
import { unitTestsPresentProblems } from "./ci/unit-tests-present.mjs";
import { unrunTests } from "./ci/unrun-tests.mjs";
import { copyProblems } from "./ownership/catalog.mjs";

/** The versions each registry already serves; scripts/refresh-registry-record.mjs brings it up to date. */
const PUBLISHED = "ci/published-versions.json";
const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const sha256 = (bytes) => crypto.createHash("sha256").update(bytes).digest("hex");
const listDirs = (root, rel) => { try { return fs.readdirSync(path.join(root, rel), { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name).sort(); } catch { return []; } };

/** `[package]` name, version and publish flag of a Cargo manifest (literal values only). */
export function cargoPackage(text) {
  const section = /^\[package\]\s*$([\s\S]*?)(?=^\[|(?![\s\S]))/m.exec(text ?? "")?.[1] ?? "";
  const field = (name) => new RegExp(`^\\s*${name}\\s*=\\s*"([^"]*)"`, "m").exec(section)?.[1];
  return { name: field("name"), version: field("version"), publish: !/^\s*publish\s*=\s*false\b/m.test(section) };
}

/** crates/<dir>/Cargo.toml packages by crate name. */
export function workspaceCrates(root) {
  const crates = new Map();
  for (const dir of listDirs(root, "crates")) {
    const pkg = cargoPackage(readText(root, `crates/${dir}/Cargo.toml`));
    if (pkg.name) crates.set(pkg.name, { ...pkg, dir: `crates/${dir}` });
  }
  return crates;
}

/** packages/<dir>/package.json manifests by package name. */
export function workspacePackages(root) {
  const packages = new Map();
  for (const dir of listDirs(root, "packages")) {
    const manifest = readJson(root, `packages/${dir}/package.json`);
    if (manifest?.name) packages.set(manifest.name, { manifest, dir: `packages/${dir}`, file: `packages/${dir}/package.json` });
  }
  return packages;
}

/** Path packages (no `source`) of a Cargo.lock: [{ name, version }]. */
export function lockPathPackages(text) {
  return String(text ?? "").split(/^\[\[package\]\]\s*$/m).slice(1).map((block) => ({
    name: /^name\s*=\s*"([^"]+)"/m.exec(block)?.[1],
    version: /^version\s*=\s*"([^"]+)"/m.exec(block)?.[1],
    source: /^source\s*=/m.test(block),
  })).filter((p) => p.name && p.version && !p.source);
}

// ---- rules: each returns [{ problem, fix? }] -----------------------------------------------------------------------------

// Every locked workspace in the repository: the root, each crate's own lock, the consumers, desktop-app-template, e2e-app, the crates'
// example apps and the spikes. A gate discovers the locked workspaces it scans (e2e-app's stale lock failed rightkit#2174's cargo-deny at
// `cargo fetch --locked`), and one left stale trips the next lane that builds it, so none is exempt (bogusyogi/orthic#36, 12:24 UTC item 4).
const LOCKED_BUILDS = /(?:^|\/)Cargo\.lock$/;

function consumerLocks({ root, files }) {
  const crates = workspaceCrates(root);
  const locks = files.filter((f) => LOCKED_BUILDS.test(f));
  const out = [];
  for (const lock of locks) {
    for (const pkg of lockPathPackages(readText(root, lock))) {
      const crate = crates.get(pkg.name);
      if (crate?.version && crate.version !== pkg.version) {
        out.push({ problem: `${lock} lists ${pkg.name} ${pkg.version} but ${crate.dir}/Cargo.toml is ${crate.version} (cargo --locked refuses to update it)`, fix: `set version = "${crate.version}" in the ${pkg.name} [[package]] entry of ${lock} (a path package: no registry change), or regenerate that lock in ${path.posix.dirname(lock)}; every crate that path-depends on ${pkg.name} owns its own lock and needs the same bump` });
      }
    }
    const manifestOf = (name) => (crates.has(name) ? readText(root, `${crates.get(name).dir}/Cargo.toml`) : null);
    for (const { name, missing } of missingLockEdges(readText(root, lock), manifestOf)) {
      out.push({ problem: `${lock} lists ${name} without ${missing.join(", ")}, which ${crates.get(name).dir}/Cargo.toml requires (cargo --locked refuses to update it)`, fix: `add ${missing.join(", ")} to the dependencies of the ${name} [[package]] entry of ${lock}, with a [[package]] entry for each one the lock does not have yet, or regenerate that lock in ${path.posix.dirname(lock)}` });
    }
  }
  return out;
}

function generatedDocs({ root, files }) {
  // Only a repository that carries the generator (RightKit) has generated docs to compare.
  if (!files.includes("scripts/generate-index.mjs")) return [];
  const r = spawnSync(process.execPath, [path.join(REPO, "scripts", "generate-index.mjs"), "--check", "--root", root], { encoding: "utf8" });
  if (r.status === 0) return [];
  const drift = `${r.stdout}${r.stderr}`.split("\n").filter((l) => l.startsWith("DRIFT")).map((l) => l.replace(/^DRIFT /, ""));
  return [{ problem: drift.length ? drift.join("; ") : `scripts/generate-index.mjs --check failed: ${(r.stderr || r.stdout).trim()}`, fix: "node scripts/generate-index.mjs, then commit INDEX.md, docs/CAPABILITY-MAP.md and, for a port matrix drift, docs/PORT-MATRIX.md, docs/port-matrix.html and docs/port-matrix.json" }];
}

// APP-BOUNDARY.md: behavior modules extracted from the legacy desktop wrappers
// must remain usable without product copy, visual tokens or a rendered layout.
export const SHARED_BEHAVIOR = new Set([
  "packages/workspace-ui/src/models/calendar.ts",
  "packages/workspace-ui/src/models/calendarNav.ts",
  "packages/workspace-ui/src/models/contacts.ts",
  "packages/workspace-ui/src/models/drive.ts",
  "packages/workspace-ui/src/models/index.ts",
  "packages/workspace-ui/src/models/labels.ts",
  "packages/workspace-ui/src/models/meet.ts",
  "packages/workspace-ui/src/models/tasks.ts",
  "packages/mail-ui/src/models/inboxParts.ts",
  "packages/mail-ui/src/models/mailActions.ts",
  "packages/mail-ui/src/models/settingsBackends.ts",
  "packages/mail-ui/src/models/useAccountSettings.ts",
  "packages/mail-ui/src/models/useAccountSwitcher.ts",
  "packages/mail-ui/src/models/useAliasSignatureDraft.ts",
  "packages/mail-ui/src/models/useAppSettings.ts",
  "packages/mail-ui/src/models/useAppSwitcher.ts",
  "packages/mail-ui/src/models/useAttachmentPdfPreview.ts",
  "packages/mail-ui/src/models/useAttachmentPreview.ts",
  "packages/mail-ui/src/models/useComposeEditor.ts",
  "packages/mail-ui/src/models/useComposeModel.ts",
  "packages/mail-ui/src/models/useFindBar.ts",
  "packages/mail-ui/src/models/useHeldWork.ts",
  "packages/mail-ui/src/models/useInboxModel.ts",
  "packages/mail-ui/src/models/useMailApp.ts",
  "packages/mail-ui/src/models/useMailOverlays.ts",
  "packages/mail-ui/src/models/useMailSearchBox.ts",
  "packages/mail-ui/src/models/useMailSettings.ts",
  "packages/mail-ui/src/models/useMailShortcuts.ts",
  "packages/mail-ui/src/models/useMailSidebar.ts",
  "packages/mail-ui/src/models/useMessageMenu.ts",
  "packages/mail-ui/src/models/usePrivacySettings.ts",
  "packages/mail-ui/src/models/useReaderMessage.ts",
  "packages/mail-ui/src/models/useReaderToolbar.ts",
  "packages/mail-ui/src/models/useReaderView.ts",
  "packages/mail-ui/src/models/useRecipientField.ts",
  "packages/mail-ui/src/models/useThreadRow.ts",
  "packages/workspace-ui/src/lib/calendarLayout.ts",
  "packages/workspace-ui/src/lib/driveFiles.ts",
  "packages/workspace-ui/src/lib/meet.ts",
  "packages/workspace-ui/src/lib/contactEditor.ts",
  "packages/workspace-ui/src/lib/latest.ts",
  "packages/workspace-ui/src/lib/html.ts",
  "packages/mail-ui/src/lib/reportFailure.ts",
  "packages/mail-ui/src/lib/host.ts",
  "packages/mail-ui/src/lib/labels.ts",
  "packages/mail-ui/src/lib/ipc/held.ts",
  "packages/mail-ui/src/components/EmailFrame.tsx",
  "packages/agent-ui-approvals/src/approvals/hooks/useApprovalCardModel.ts",
  "packages/agent-ui-approvals/src/approvals/hooks/useAgentsSettingsModel.ts",
  "packages/agent-ui-approvals/src/approvals/lib/approvalQueue.ts",
  "packages/agent-ui-approvals/src/approvals/lib/agentLabels.ts",
  "packages/mail-ui/src/lib/theme.ts",
  "packages/mail-ui/src/views/useComposeSettingsModel.ts",
  "packages/mail-ui/src/views/useSidebarModel.ts",
  "packages/mail-ui/src/views/useStorageSettingsModel.ts",
  "packages/video-ui/src/app/hooks/recentProjects.ts",
  "packages/video-ui/src/app/hooks/useProgress.ts",
  "packages/video-ui/src/app/hooks/useVideoAssembly.ts",
  "packages/video-ui/src/app/hooks/useVideoAssets.ts",
  "packages/video-ui/src/app/hooks/useVideoBatchDelivery.ts",
  "packages/video-ui/src/app/hooks/useVideoBundleExport.ts",
  "packages/video-ui/src/app/hooks/useVideoExports.ts",
  "packages/video-ui/src/app/hooks/useVideoPrompt.ts",
  "packages/video-ui/src/app/hooks/useVideoSources.ts",
  "packages/video-ui/src/app/hooks/useVideoFramingReview.ts",
  "packages/video-ui/src/app/hooks/useVideoHome.ts",
  "packages/video-ui/src/app/hooks/useVideoPhrases.ts",
  "packages/video-ui/src/app/hooks/useVideoProjects.ts",
  "packages/video-ui/src/app/hooks/useVideoRecipeLibrary.ts",
  "packages/video-ui/src/app/hooks/useVideoRecipe.ts",
  "packages/video-ui/src/app/hooks/useVideoRetention.ts",
  "packages/video-ui/src/app/hooks/useVideoSettings.ts",
  "packages/video-ui/src/app/hooks/useVideoShorts.ts",
  "packages/video-ui/src/app/hooks/useVideoWorkspace.ts",
  "packages/video-ui/src/app/lib/progressViewModel.ts",
  "packages/video-ui/src/workspace.ts",
  "packages/video-ui/src/editor/useVideoTimelineEditor.ts",
  "packages/video-ui/src/editor/colour.ts",
  "packages/video-ui/src/editor/useColourGrade.ts",
  "packages/video-ui/src/editor/gesture.ts",
  "packages/video-ui/src/editor/useTimelineGestures.ts",
  "packages/video-ui/src/editor/useClipMedia.ts",
  "packages/video-ui/src/editor/transcript.ts",
  "packages/video-ui/src/editor/useTranscriptEditor.ts",
  "packages/video-ui/src/editor/inspector.ts",
  "packages/video-ui/src/editor/useInspectorDrafts.ts",
  "packages/video-ui/src/editor/commit.ts",
  "packages/video-ui/src/editor/changes.ts",
  "packages/video-ui/src/editor/useChangeReview.ts",
  "packages/video-ui/src/editor/caption.ts",
  "packages/video-ui/src/editor/useCaptionCorrections.ts",
  "packages/video-ui/src/hooks/usePlayback.ts",
  "packages/video-ui/src/hooks/useRangePlayback.ts",
  "packages/video-ui/src/lib/projectCard.ts",
  "packages/video-ui/src/app/demo/view.ts",
  "packages/video-ui/src/lib/renderCard.ts",
  "packages/video-ui/src/lib/retention.ts",
  "packages/video-ui/src/lib/presets.ts",
  "packages/video-ui/src/lib/readiness.ts",
]);
const PRODUCT_NAME = /\b(?:HeardRight|ViewRight|Pulse|CodeRight|GenRight|CutRight|ScrapeRight|MailRight|PostRight)\b/;
const PRODUCT_CLASS = /["'`](?:hr|vr|cr|gr|sr|mr|pr|pulse)-[a-z][\w-]*/i;
const COLOR_LITERAL = /["'`]\s*(?:#(?:[\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})\b|(?:rgba?|hsla?|oklch|oklab)\s*\()/i;

function sharedBehaviorPresentation({ root, files }) {
  const findings = [];
  for (const file of files) {
    if (!SHARED_BEHAVIOR.has(file)) continue;
    const lines = (readText(root, file) ?? "").split("\n");
    for (const [index, line] of lines.entries()) {
      if (PRODUCT_NAME.test(line) || PRODUCT_CLASS.test(line) || COLOR_LITERAL.test(line)) {
        findings.push({
          file,
          problem: `${file}:${index + 1} contains a product name, app-prefixed class or literal color in shared behavior`,
          fix: "supply presentation through app composition, callbacks or theme tokens",
        });
      }
    }
  }
  return findings;
}

// ---- G25 and G26: bugs that only a Windows or macOS runner showed, found from files alone ----------------------------------------
// Both police RightKit's own tree (they switch on scripts/preflight.mjs being committed), so an app checked from here stays quiet.

const RIGHTKIT_TREE = "scripts/preflight.mjs";
const VENDORED_OR_INSTALLED = /(^|\/)(node_modules|vendor|target)\//;

/** git's own test for "this is not text" (convert.c convert_is_binary): a NUL, a lone CR, or mostly non-printable bytes. */
export function looksBinary(bytes) {
  let printable = 0, nonprintable = 0, nul = 0, loneCr = 0;
  for (let i = 0; i < bytes.length; i++) {
    const c = bytes[i];
    if (c === 13) { if (bytes[i + 1] === 10) i++; else loneCr++; continue; }
    if (c === 10) continue;
    if (c === 127) nonprintable++;
    else if (c < 32) {
      if (c === 8 || c === 9 || c === 12 || c === 27) printable++;
      else { if (c === 0) nul++; nonprintable++; }
    } else printable++;
  }
  if (bytes.length > 0 && bytes[bytes.length - 1] === 26) nonprintable--; // a trailing ^Z is not counted
  return loneCr > 0 || nul > 0 || (printable >> 7) < nonprintable;
}

/** G25: a Windows checkout (core.autocrlf=true, the default of Git for Windows and of the hosted runners) writes CRLF into every
 * text file whose .gitattributes entry leaves `eol` unset. A test that compares such a file byte for byte, or a generator that
 * hashes it, passes on Linux and macOS and fails only there (docs/RELEASE-EXPORTS.md in release-exports.test.mjs, #1187; the Swift
 * Right Suite API projection of #1175, which scripts/gen-suite-api.mjs compares strictly and .gitattributes did not list). The
 * repository pins `* text=auto eol=lf` once; this refuses a text file that line no longer reaches. `-text` (bytes kept as
 * committed) and `eol=crlf` (a .bat or .cmd) are pinned too: git converts nothing on any host, or the same thing on every host. */
function eolPinned({ root, files, repo = REPO }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  const paths = files.filter((f) => !/(^|\/)node_modules\//.test(f)); // vendored trees stay in: their bytes are the ones that get hashed
  const r = spawnSync("git", ["--work-tree", root, "check-attr", "-z", "--stdin", "text", "eol"], { cwd: repo, env: gitEnv(), input: paths.join("\0"), encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (r.error || r.status !== 0) throw new Error(`git check-attr failed: ${r.error?.message ?? r.stderr.trim()}`);
  const fields = r.stdout.split("\0");
  const seen = new Map();
  for (let i = 0; i + 2 < fields.length; i += 3) seen.set(fields[i], { ...seen.get(fields[i]), [fields[i + 1]]: fields[i + 2] });
  const loose = [];
  for (const [file, a] of seen) {
    if (a.text === "unset" || a.eol === "lf" || a.eol === "crlf") continue;
    let bytes;
    try { bytes = fs.readFileSync(path.join(root, file)); } catch { continue; } // a submodule directory
    // Nothing to convert in a file without a line break (git's i/none), or in a binary one.
    if (bytes.includes(10) && !looksBinary(bytes)) loose.push(file);
  }
  if (!loose.length) return [];
  loose.sort();
  return [{
    problem: `${loose.length} tracked text file(s) have no pinned line ending: .gitattributes leaves eol to core.autocrlf, so a Windows checkout writes CRLF and a byte-for-byte comparison or hash of them fails there (${loose.slice(0, 5).join(", ")}${loose.length > 5 ? `, and ${loose.length - 5} more` : ""})`,
    fix: "make `* text=auto eol=lf` the first line of .gitattributes again, or give the file its own entry: `text eol=lf`, `-text` when its bytes must stay as committed, `eol=crlf` for a .bat or .cmd",
  }];
}

// G26 reads test files with a small scanner: strings, template literals, comments and regex literals are skipped, and each
// identifier is reported with the callee of every call that encloses it.
function skipQuoted(text, at) {
  const quote = text[at];
  let i = at + 1;
  while (i < text.length && text[i] !== quote) {
    if (text[i] === "\\") i++;
    else if (quote === "`" && text[i] === "$" && text[i + 1] === "{") {
      let depth = 1;
      for (i += 2; i < text.length && depth; i++) {
        if (text[i] === "{") depth++;
        else if (text[i] === "}") depth--;
        else if (text[i] === "`" || text[i] === '"' || text[i] === "'") i = skipQuoted(text, i) - 1;
      }
      i--;
    } else if (quote !== "`" && text[i] === "\n") return i;
    i++;
  }
  return i + 1;
}
function skipRegex(text, at) {
  let i = at + 1, inClass = false;
  for (; i < text.length && text[i] !== "\n"; i++) {
    if (text[i] === "\\") i++;
    else if (text[i] === "[") inClass = true;
    else if (text[i] === "]") inClass = false;
    else if (text[i] === "/" && !inClass) return i + 1;
  }
  return at + 1;
}
function* identifiersWithCallers(text) {
  const callers = [];
  let last = "";
  for (let i = 0; i < text.length;) {
    const c = text[i];
    if (c === "/" && text[i + 1] === "/") { while (i < text.length && text[i] !== "\n") i++; continue; }
    if (c === "/" && text[i + 1] === "*") { const end = text.indexOf("*/", i + 2); i = end < 0 ? text.length : end + 2; continue; }
    if (c === '"' || c === "'" || c === "`") { i = skipQuoted(text, i); last = '"'; continue; }
    if (c === "/" && (last === "" || "(,=:[!&|?{};".includes(last))) { i = skipRegex(text, i); last = "/"; continue; }
    if (/[A-Za-z_$]/.test(c)) {
      let j = i + 1;
      while (j < text.length && /[\w$]/.test(text[j])) j++;
      yield { name: text.slice(i, j), at: i, property: text[i - 1] === "." || /^\s*:/.test(text.slice(j, j + 8)), callers: callers.slice() };
      last = "a";
      i = j;
      continue;
    }
    if (c === "(") callers.push(/([\w$.]+)\s*$/.exec(text.slice(Math.max(0, i - 80), i))?.[1] ?? "");
    else if (c === ")") callers.pop();
    if (!/\s/.test(c)) last = c;
    i++;
  }
}

const PATH_BUILDERS = new Set(["path.join", "path.resolve", "path.posix.join", "path.win32.join", "join", "resolve"]);
const ASSERT_EQUALITY = /^assert(?:\.strict)?\.(?:equal|strictEqual|deepEqual|deepStrictEqual|notEqual|notStrictEqual|notDeepEqual|notDeepStrictEqual)$/;
const TEST_FILE = /\.test\.(?:mjs|cjs|js|mts|ts)$/;
const TEST_START = /^[ \t]*(?:test|it)(?:\.\w+)?\(/gm;
const escapeRegExp = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** G26: macOS puts os.tmpdir() behind the /var -> /private/var symlink, so code that answers real paths (realpathSync, a child's
 * cwd) answers /private/var/... for a directory the test built as /var/.... A test that already resolves its temp directory in one
 * place (`realpathSync(app)`, to compare a child's cwd) knows this; if the same test also puts that unresolved directory into an
 * expected path (`assert.equal(found, path.join(app, ...))`), the comparison fails on the Mac only (outdated-command.test.mjs
 * before #1187). Decided per test() block from the file alone: an unresolved temp directory in a test that never resolves it, or
 * one compared only with what the code echoes back, is correct and is not reported. */
function gateTableTwice({ root, files }) {
  return repeatedGateTables(readText(root, ".gate.toml") ?? "").map((problem) => ({ file: ".gate.toml", subject: "table", problem }));
}

function tmpdirRealpath({ root, files }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  const out = [];
  for (const file of files) {
    if (!TEST_FILE.test(file) || VENDORED_OR_INSTALLED.test(file)) continue;
    const text = readText(root, file);
    if (!text || !text.includes("realpath")) continue;
    const starts = [...text.matchAll(TEST_START)].map((m) => m.index);
    for (let k = 0; k < starts.length; k++) {
      const block = text.slice(starts[k], starts[k + 1] ?? text.length);
      const resolved = new Set([...block.matchAll(/\brealpath(?:Sync)?(?:\.native)?\(\s*([A-Za-z_$][\w$]*)\s*\)/g)].map((m) => m[1]));
      for (const name of resolved) {
        // Bound in this test straight from a temp-directory creator (mkdtemp*, tempDir, tmp, scratch...), not already resolved: a path
        // derived from another call is not a temp root, and whether that call resolves it is not decidable from here.
        if (!new RegExp(`(?:const|let)\\s+${escapeRegExp(name)}\\s*=\\s*(?=\\S)(?!(?:await\\s+)?(?:\\w+\\.)*realpath)(?:await\\s+)?(?:\\w+\\.)*(?:mkdtemp|temp|tmp|scratch|withTemp)\\w*\\s*\\(`).test(block)) continue;
        const use = [...identifiersWithCallers(block)].find((u) => {
          if (u.name !== name || u.property) return false;
          let depth = u.callers.length - 1;
          while (depth >= 0 && PATH_BUILDERS.has(u.callers[depth])) depth--;
          return depth >= 0 && ASSERT_EQUALITY.test(u.callers[depth]);
        });
        if (!use) continue;
        const line = text.slice(0, starts[k] + use.at).split("\n").length;
        out.push({ file, subject: name, problem: `${file}:${line} compares ${name}, a temp directory this test keeps unresolved, although the same test passes ${name} to realpath: macOS reports os.tmpdir() as /var/..., and the code under test answers its real path /private/var/..., so the comparison fails there`, fix: `bind ${name} to realpathSync(...) where the test creates it, so every path built from it is already a real path` });
      }
    }
  }
  return out;
}

/** G29: a published crate's manifest is frozen at its version (scripts/ci/published-manifest.mjs). Compares the push's base (RK_PUSH_BEFORE, else the
 * merge base with origin/main) with the checked commit: a crate whose RightKit requirements changed, directly or through the root's
 * [workspace.dependencies], while it kept a version the feed records as published, is refused. */
function rangeGit(repo) {
  const run = (args, input) => spawnSync("git", args, { cwd: repo, env: gitEnv(), input, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });
  const one = (args) => { const r = run(args); return r.status === 0 ? r.stdout.trim() : null; };
  // A git path listing, NUL-split so git never quotes a path. A failed listing must not read as "nothing changed", and a path with a
  // line break would shift the line-based batch reads below onto the wrong file, so both refuse.
  const list = (args) => {
    const r = run([args[0], "-z", ...args.slice(1)]); // before any "--", after which -z would be a path
    if (r.status !== 0) throw new Error(`git ${args.join(" ")} failed`);
    const paths = r.stdout.split("\0").filter(Boolean);
    if (paths.some((file) => /[\n\r\u2028\u2029]/.test(file))) throw new Error(`git ${args[0]}: a path under ${args.at(-1)} has a line break in its name`);
    return paths;
  };
  return { run, one, list };
}

function contentRange(repo, base, head) {
  if (!base || base === head) return null;
  const { run, one, list } = rangeGit(repo);
  // One git process per revision: `cat-file --batch` answers every file in order.
  const readAll = (rev, files) => {
    const r = spawnSync("git", ["cat-file", "--batch"], { cwd: repo, env: gitEnv(), input: files.map((f) => `${rev}:${f}`).join("\n") + "\n", maxBuffer: 256 * 1024 * 1024 });
    const bytes = r.stdout ?? Buffer.alloc(0); const out = new Map(); let at = 0;
    for (const f of files) {
      const nl = bytes.indexOf(0x0a, at); if (nl < 0) break;
      const header = bytes.subarray(at, nl).toString("utf8"); at = nl + 1;
      if (/ missing$/.test(header)) continue;
      const size = Number(header.split(" ")[2]);
      out.set(f, bytes.subarray(at, at + size).toString("utf8")); at += size + 1;
    }
    return out;
  };
  let published = {};
  try { published = JSON.parse(one(["show", `${head}:${PUBLISHED}`]) ?? "{}").registry?.cargo ?? {}; } catch { published = {}; }
  return { run, one, list, head, base, readAll, published };
}

/** Committed push range: use its previous tip when appropriate, otherwise the merge base with origin/main. */
export function pushRange({ repo, commit, trunk = "origin/main", env = process.env, parentFallback = false }) {
  const { run, one } = rangeGit(repo);
  const head = one(["rev-parse", "--verify", `${commit}^{commit}`]);
  if (!head) return null;
  const named = String(env.RK_PUSH_BEFORE ?? "").trim();
  // The previous tip counts only when it is an ancestor of the head (not after a force push or on a pull request's synchronize).
  const ancestor = (rev) => run(["merge-base", "--is-ancestor", rev, head]).status === 0;
  // A branch is judged against where it leaves the trunk, never against its own previous tip: after it merges the
  // trunk in, before..head carries the trunk's own changes, which were judged when they landed (bogusyogi/orthic#36:
  // #2179's merge from main was refused for #2180's build.rs). A push to the trunk keeps before..head. Same rule as G28.
  const trunkTip = one(["rev-parse", "--verify", "--quiet", `${trunk}^{commit}`]);
  const onTrunk = !trunkTip || run(["merge-base", "--is-ancestor", head, trunkTip]).status === 0;
  const fromTrunk = trunkTip ? one(["merge-base", head, trunkTip]) : null;
  const base = (onTrunk && /^[0-9a-f]{40,64}$/.test(named) && !/^0+$/.test(named) && one(["rev-parse", "--verify", `${named}^{commit}`]) && ancestor(named) && named) || fromTrunk;
  // parentFallback: with neither a usable RK_PUSH_BEFORE nor the trunk (a packaged copy has no origin/main) the commit's first parent is the
  // base, as lint-waiver-added takes it; a commit with no parent returns `noBase` so the caller can refuse instead of comparing nothing.
  let from = base;
  if (!from && parentFallback && !trunkTip) {
    from = one(["rev-parse", "--verify", "--quiet", `${head}~1^{commit}`]);
    if (!from) {
      let feed = {};
      try { feed = JSON.parse(one(["show", `${head}:${PUBLISHED}`]) ?? "{}").registry?.cargo ?? {}; } catch { feed = {}; }
      return { noBase: true, head, published: feed };
    }
  }
  return contentRange(repo, from, head);
}

function publishedManifestFrozen({ repo = REPO, commit = "HEAD", range = pushRange({ repo, commit, parentFallback: true }) }) {
  if (!range) return [];
  if (range.noBase) {
    if (!Object.keys(range.published).length) return [];
    return [{ subject: "published-manifest-frozen", problem: "no base to compare: neither RK_PUSH_BEFORE, origin/main nor a parent commit exists, so a published crate's manifest could not be compared", fix: "set RK_PUSH_BEFORE to the push's previous tip, or run it in a checkout that has origin/main or history" }];
  }
  const { list, head, base, readAll, published } = range;
  const changed = list(["diff", "--name-only", base, head, "--", "Cargo.toml", "crates/*/Cargo.toml"]);
  if (!changed.length) return [];
  const rootChanged = changed.includes("Cargo.toml");
  const dirsAt = (rev) => list(["ls-tree", "-d", "--full-tree", "--name-only", rev, "--", "crates/"]);
  const dirs = rootChanged ? dirsAt(head) : changed.filter((f) => f !== "Cargo.toml").map((f) => f.slice(0, -"/Cargo.toml".length));
  const files = ["Cargo.toml", ...dirs.map((d) => `${d}/Cargo.toml`)];
  const before = readAll(base, files); const after = readAll(head, files);
  const crates = (m) => new Map(dirs.filter((d) => m.has(`${d}/Cargo.toml`)).map((d) => [d, m.get(`${d}/Cargo.toml`)]));
  return frozenManifestProblems({ before: { root: before.get("Cargo.toml") ?? "", crates: crates(before) }, after: { root: after.get("Cargo.toml") ?? "", crates: crates(after) }, published })
    .map((p) => ({ subject: p.crate, problem: `${p.dir}/Cargo.toml: ${p.crate} ${p.version} is published, and this push changes its RightKit requirements at that version (${p.changed.join("; ")}); crates.io keeps ${p.version}'s old manifest, so consumers would lock the old requirements`, fix: `raise ${p.crate}'s version (a patch is enough) in the same push` }));
}

/** G34: a published crate's packaged contents are frozen at its version (scripts/ci/published-contents.mjs). Same push range as G29: a crate
 * folder with a changed file `cargo package` ships, at a version the feed records as published (registry.cargo), is refused.
 * `assumeLive` answers for a feed that lists the version each changed crate had before the push. */
function publishedContentsFrozen({ repo = REPO, commit = "HEAD", range = pushRange({ repo, commit }), assumeLive = false }) {
  if (!range) return [];
  const { list, run, head, base, readAll } = range;
  const changes = new Map();
  for (const f of list(["diff", "--no-renames", "--name-only", base, head, "--", "crates/"])) {
    const m = /^(crates\/[^/]+)\/(.+)$/.exec(f); if (!m) continue;
    if (!changes.has(m[1])) changes.set(m[1], []);
    changes.get(m[1]).push(m[2]);
  }
  if (!changes.size) return [];
  const FEED = PUBLISHED;
  const files = ["Cargo.toml", FEED, ...[...changes.keys()].map((d) => `${d}/Cargo.toml`)];
  const before = readAll(base, files); const after = readAll(head, files);
  const feed = (m) => { try { return JSON.parse(m.get(FEED) ?? "{}"); } catch { return {}; } };
  // Published at EITHER revision: a push that also edits the feed cannot unpublish the version it changes.
  const published = assumeLive
    ? new Map([...before].filter(([file]) => file.startsWith("crates/")).map(([, text]) => packageIdentity(text, before.get("Cargo.toml") ?? ""))
      .filter((crate) => crate.name && crate.version).map((crate) => [crate.name, new Set([crate.version])]))
    : publishedVersions(feed(before), feed(after));
  // Pair by package name, so a crate whose folder moves in the same push is still compared with itself.
  const byName = new Map();
  for (const dir of changes.keys()) {
    for (const [side, m] of [["before", before], ["after", after]]) {
      const text = m.get(`${dir}/Cargo.toml`); if (text === undefined) continue;
      const name = packageIdentity(text, m.get("Cargo.toml") ?? "").name; if (!name) continue;
      if (!byName.has(name)) byName.set(name, {});
      Object.assign(byName.get(name), { [`${side}Dir`]: dir, [side]: text });
    }
  }
  const matched = [...byName.values()].filter((pair) => pair.before !== undefined && pair.after !== undefined);
  // The two committed trees answer every moved-crate diff. Keep modes as well as object IDs (mode-only changes
  // are part of git diff), and keep NUL-delimited names so spaces or non-ASCII do not become lost paths.
  const trees = new Map();
  const treeAt = (rev) => {
    if (trees.has(rev)) return trees.get(rev);
    const r = run(["ls-tree", "-rz", "--full-tree", rev, "--", "crates/"]);
    if (r.status !== 0) throw new Error(`git ls-tree failed for ${rev}`);
    const byDir = new Map();
    for (const line of r.stdout.split("\0").filter(Boolean)) {
      const tab = line.indexOf("\t");
      const m = /^(crates\/[^/]+)\/([\s\S]+)$/.exec(line.slice(tab + 1));
      if (!m) continue;
      if (!byDir.has(m[1])) byDir.set(m[1], new Map());
      byDir.get(m[1]).set(m[2], line.slice(0, tab));
    }
    trees.set(rev, byDir);
    return byDir;
  };
  const pairs = matched.map((pair) => {
    if (pair.beforeDir === pair.afterDir) return { ...pair, files: changes.get(pair.afterDir) };
    const was = treeAt(base).get(pair.beforeDir); const now = treeAt(head).get(pair.afterDir);
    if (!was || !now) throw new Error(`missing committed tree for moved crate ${pair.beforeDir} -> ${pair.afterDir}`);
    const files = [...new Set([...was.keys(), ...now.keys()])].filter((rel) => was.get(rel) !== now.get(rel));
    return { ...pair, files };
  });
  // Test-only changes need no version: judge changed Rust files and Cargo.toml without test code, and read their possible
  // module declarations. A Rust file under tests/ needs a scan of src and build.rs: reuse the committed trees when already read.
  const sourced = pairs.some((pair) => pair.files.some(isOwnTestFile));
  if (sourced) {
    for (const rev of [base, head]) {
      for (const [dir, files] of treeAt(rev)) {
        if (/[\n\r\u2028\u2029]/.test(dir) || [...files.keys()].some((rel) => /[\n\r\u2028\u2029]/.test(rel))) {
          throw new Error("git ls-tree: a path under crates/ has a line break in its name");
        }
      }
    }
  }
  const sourcesAt = (rev, dir) => [...(treeAt(rev).get(dir)?.keys() ?? [])]
    .filter((f) => f === "build.rs" || (f.startsWith("src/") && f.endsWith(".rs"))).map((f) => `${dir}/${f}`);
  const plans = pairs.map((pair) => {
    const wanted = new Set();
    for (const rel of pair.files) {
      if (rel !== "Cargo.toml" && !rel.endsWith(".rs")) continue;
      wanted.add(rel);
      for (const parent of moduleParents(rel)?.parents ?? []) wanted.add(parent);
    }
    const own = pair.files.some(isOwnTestFile);
    return { pair, wanted, sources: own ? { before: sourcesAt(base, pair.beforeDir).map((path) => `${base}:${path}`), after: sourcesAt(head, pair.afterDir).map((path) => `${head}:${path}`) } : null };
  });
  const objects = readObjects(repo, plans.flatMap(({ pair, wanted, sources }) => [
    ...[...wanted].flatMap((rel) => [`${base}:${pair.beforeDir}/${rel}`, `${head}:${pair.afterDir}/${rel}`]),
    ...(sources ? [...sources.before, ...sources.after] : []),
  ]));
  const textOf = (spec) => objects.get(spec)?.bytes.toString("utf8");
  for (const { pair, wanted, sources } of plans) {
    const rev = { before: base, after: head };
    pair.read = (side, rel) => (wanted.has(rel) ? textOf(`${rev[side]}:${pair[`${side}Dir`]}/${rel}`) : undefined);
    if (sources) {
      const held = { before: sources.before.map(textOf).filter((text) => text !== undefined), after: sources.after.map(textOf).filter((text) => text !== undefined) };
      pair.sources = (side) => held[side];
    }
  }
  return frozenContentProblems({ pairs, beforeRoot: before.get("Cargo.toml") ?? "", afterRoot: after.get("Cargo.toml") ?? "", published })
    .map((p) => p.kind === "contents"
      ? { subject: p.crate, problem: `${p.dir}: ${p.crate} ${p.version} is published, and this push changes files its package ships at that version (${p.files.slice(0, 5).join(", ")}${p.files.length > 5 ? `, and ${p.files.length - 5} more` : ""}); crates.io keeps ${p.version}'s files, so package verify and every consumer build the old ones`, fix: `raise ${p.crate}'s version (a patch is enough) in the same push, with its CHANGELOG entry; or keep the change out of the package (a test outside its include list)` }
      : p.kind === "lowered"
        ? { subject: p.crate, problem: `${p.dir}: ${p.crate}'s version goes down, ${p.was} -> ${p.version}; a crate's version only rises`, fix: `keep ${p.was} or raise it` }
        : { subject: p.crate, problem: `${p.dir}: ${p.crate}'s version moves ${p.was} -> ${p.version}, a version already published; main would then hold this push's files under the number crates.io keeps for other files`, fix: `keep ${p.was} (or raise it); a published version is never reused` });
}

/** G45: G34 is only as good as its record. For days it listed 0.8.20 of a crate that was live at 0.9.9, and changed crates kept published
 * versions (bogusyogi/rightkit#2960). Preflight reads files only, so it cannot ask a registry. It asks for a fresh record instead, and
 * only when that could change G34's answer. A refresh rewrites the same generated files in every branch that makes one, so it is made once
 * a batch: the rule fails on `main` and `batch/*`, and is a note on any other branch. */
const RECORD_HOURS = 6;
function onBatchOrMain({ one, head }, env = process.env) {
  const refs = (one(["for-each-ref", "--format=%(refname)", `--points-at=${head}`, "refs/heads", "refs/remotes/origin"]) ?? "").split("\n")
    .map((ref) => ref.replace(/^refs\/(?:heads|remotes\/origin)\//, ""));
  return [...refs, env.GITHUB_HEAD_REF || env.GITHUB_REF_NAME || ""].some((name) => name === "main" || name.startsWith("batch/"));
}
function registryRecordFresh({ repo = REPO, commit = "HEAD", range = pushRange({ repo, commit }) }) {
  if (!range) return [];
  const text = range.one(["show", `${range.head}:${PUBLISHED}`]);
  if (!text) return [];
  const at = JSON.parse(text).refreshedAt;
  const age = Date.parse(range.one(["show", "-s", "--format=%cI", range.head])) - Date.parse(at);
  if (age <= RECORD_HOURS * 3_600_000) return [];
  const refused = new Set(publishedContentsFrozen({ repo, commit, range }).map((p) => p.subject));
  const names = publishedContentsFrozen({ repo, commit, range, assumeLive: true }).map((p) => p.subject).filter((name) => !refused.has(name));
  if (!names.length) return [];
  return [{ subject: "registry-record-fresh", note: !onBatchOrMain(range), problem: `${PUBLISHED} was last refreshed ${at ?? "at an unknown time"}, more than ${RECORD_HOURS} hours before this commit, and this push changes ${names.length} crate(s) at a version it does not list as published (${names.slice(0, 8).join(", ")}${names.length > 8 ? `, and ${names.length - 8} more` : ""}); that version may be live by now`, fix: "node scripts/refresh-registry-record.mjs, commit what it wrote, and raise each version it then lists as published" }];
}

// G32: no crate an app ships reads a release-switch selector in non-test source (scripts/ci/release-switch-reads.mjs). Gate 0.6.97 Tier 1
// t8 refused pulse-hub.exe at package for rightkit-control's RIGHTKIT_QA_HIDDEN read (bogusyogi/rightkit#2003); only the built binary showed it.
function releaseSwitchReads({ root, files }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  const registry = readJson(root, "ci/release-switch-names.json");
  return releaseSwitchReadProblems({ files, read: (file) => readText(root, file) ?? "", registry })
    .map((p) => ({ subject: p.subject, problem: p.problem, fix: "take the option from the owner session or the per-run launch file, never from a deny-listed environment name; QA-only code goes behind #[cfg(test)] or into rightkit-qa" }));
}

// G35: a build script reads and watches only its own crate (scripts/ci/build-script-scope.mjs). rightkit-context-runtime 0.1.7 ran git
// and watched RightKit's HEAD, so every commit rebuilt it; only the R2.2 step 4 leaf check showed it, after a 3 h 47 min cold build (#2184).
function buildScriptScope({ root, files }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  return buildScriptScopeProblems({ files, read: (file) => readText(root, file) ?? "", sha256, exceptions: readJson(root, "ci/build-script-scope.json") ?? {} });
}

// G39: a changelog that says Breaking under a number that says compatible (scripts/ci/breaking-version.mjs). The registry record is the
// last published version; the tree's version and changelog are this commit's.
function breakingVersion({ root }) {
  const feed = readJson(root, PUBLISHED);
  if (!feed) return [];
  const unit = (name, version, dir) => ({ name, version, file: `${dir}/CHANGELOG.md`, changelog: readText(root, `${dir}/CHANGELOG.md`) });
  const units = [
    ...[...workspaceCrates(root)].map(([name, crate]) => unit(name, crate.version, crate.dir)),
    ...[...workspacePackages(root)].map(([name, pkg]) => unit(name, pkg.manifest.version, pkg.dir)),
  ];
  return breakingVersionProblems({ units, published: { ...feed.registry?.cargo, ...feed.registry?.npm } });
}

/** G49: a published crate holds every file its source includes (scripts/ci/packed-includes.mjs). */
function packedIncludes({ root, files }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  const parse = loadTomlParse();
  const crates = files.filter((file) => /^crates\/[^/]+\/Cargo\.toml$/.test(file)).flatMap((file) => {
    const text = readText(root, file) ?? "";
    if (!/^(?:include|exclude)\s*=/m.test(text)) return [];
    const { package: pkg } = parse(text);
    return pkg && pkg.publish !== false ? [{ name: pkg.name, dir: path.posix.dirname(file), include: pkg.include, exclude: pkg.exclude }] : [];
  });
  return packedIncludeProblems({ crates, files, read: (file) => readText(root, file) });
}

/** G42: every committed JavaScript test is started by a gate step, and every npm package that can be published has a gate workspace. */
function nodeTestsRun({ root, files }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  const gate = loadTomlParse()(readText(root, ".gate.toml") ?? "");
  return [...unrunNodeTests({ files, gate, read: (file) => readText(root, file) ?? "", readJson: (file) => readJson(root, file) }), ...ungatedPackages({ packages: workspacePackages(root), gate })];
}

/** The ownership catalog holds what the units declare, and every byte copy of it equals its source (rightkit#2122). */
function catalogCurrent({ root, files }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  return copyProblems(root).map((problem) => ({ problem, fix: "node scripts/ownership/catalog.mjs (--approve-new-capabilities for a new unit), then commit what it wrote" }));
}

/** G46: every RightKit crate, workspace NPM package, and non-C Swift library target has tests, and regressions.json is valid and frozen. */
function unitTestsPresent({ root, files }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  return unitTestsPresentProblems({ root, files, parseToml: loadTomlParse() });
}

/** G47: no failure in regressions.json is back. */
function regressionsHold({ root, files }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  return regressionProblems({ root, register: readJson(root, "regressions.json") });
}

/** G48: no crate has tests behind a feature that no build turns on. Gate checks it too, but only when it builds, after the merge. */
function featureTestsRun({ root, files }) {
  if (!files.includes(RIGHTKIT_TREE)) return [];
  return unrunTests({ root, files, parseToml: loadTomlParse() }).map((problem) => ({ file: ".gate.toml", problem, fix: "name the feature under [workspace.<crate>] features in .gate.toml, in the same change that adds it" }));
}

export const RULES = Object.freeze([
  { id: "eol-pinned", gap: "G25", run: eolPinned },
  { id: "published-manifest-frozen", gap: "G29", run: publishedManifestFrozen },
  { id: "published-contents-frozen", gap: "G34", run: publishedContentsFrozen },
  { id: "registry-record-fresh", gap: "G45", run: registryRecordFresh },
  { id: "consumer-locks", gap: "G08", run: consumerLocks },
  { id: "packed-includes", gap: "G49", run: packedIncludes },
  { id: "file-url", gap: "G12", run: fileUrls },
  { id: "generated-docs", gap: "G10", run: generatedDocs },
  { id: "shared-behavior-presentation", gap: "G40", run: sharedBehaviorPresentation },
  { id: "tmpdir-realpath", gap: "G26", run: tmpdirRealpath },
  { id: "gate-table-twice", gap: "G41", run: gateTableTwice },
  { id: "release-switch-reads", gap: "G32", run: releaseSwitchReads },
  { id: "build-script-scope", gap: "G35", run: buildScriptScope },
  { id: "catalog-current", gap: "G38", run: catalogCurrent },
  { id: "breaking-version", gap: "G39", run: breakingVersion },
  { id: "node-tests-run", gap: "G42", run: nodeTestsRun },
  { id: "unit-tests-present", gap: "G46", run: unitTestsPresent },
  { id: "regressions-hold", gap: "G47", run: regressionsHold },
  { id: "feature-tests-run", gap: "G48", run: featureTestsRun },
  { id: "lint-waiver-added", gap: "G30", run: lintWaiversAdded },
  { id: "qa-platform", gap: "G13", run: qaPlatform },
  { id: "test-harness", gap: "G14", run: testHarness },
  { id: "scenario-skip", gap: "G15", run: scenarioSkip },
  { id: "ffmpeg-release-escape", gap: "G19", run: ffmpegReleaseEscape },
  { id: "speech-link", gap: "G21", run: speechLink },
  { id: "suite-key-literal", gap: "C3-04", run: ({ root, files }) => suiteKeyLiteral(root, files) },
  { id: "suite-updater-key", gap: "C3-14", run: ({ root, files }) => suiteUpdaterKey(root, files) },
  { id: "engine-record-store", gap: "C3-05", run: ({ root, files }) => engineRecordStore(root, files) },
  { id: "secret-scan", gap: "G44", run: ({ root, files }) => repositorySecrets(root, files).map((problem) => ({ problem })) },
  { id: "layer-reach", gap: "CA-13", run: layerBoundaries },
]);

/** Run the selected rules over an exported tree. A rule that throws is a failure, never a pass. */
export function runRules({ root, commit, files, repo = REPO, only = null, rules = RULES }) {
  return withKeptReads(() => {
    const failures = []; const notes = [];
    for (const rule of rules) {
      if (only && !only.includes(rule.id)) continue;
      let found;
      try { found = rule.run({ root, commit, files, repo }); }
      catch (error) { found = [{ problem: `the rule itself failed: ${error.message}` }]; }
      for (const f of found) (f.note ? notes : failures).push({ rule: rule.id, gap: rule.gap, ...f });
    }
    return { failures, notes };
  });
}

/**
 * The folders of the workspaces a build named (OD-31), or null for the whole repository: no name given, or a workspace at the root named.
 * A name with a [workspace.x] entry is its dir (crates/<name> without one). A name without an entry is a unit Gate discovered:
 * crates/<name> or packages/<name> whose manifest carries that name (`manifestName(file)` reads it). A name that is neither is an
 * error, never "everything": a typo must not turn a named build into a whole-repository one, nor the reverse.
 */
export function namedFolders(names, gateToml, manifestName = () => null) {
  const ids = String(names ?? "").split(/\s+/).filter(Boolean);
  if (!ids.length) return null;
  const folders = [];
  let root = false;
  for (const id of ids) {
    const body = gateToml.split(`[workspace.${id}]\n`)[1]?.split(/^\[/m)[0];
    let dir = body === undefined ? null : /^dir\s*=\s*"([^"]*)"/m.exec(body)?.[1] ?? `crates/${id}`;
    if (dir === null) {
      dir = [[`crates/${id}`, "Cargo.toml"], [`packages/${id}`, "package.json"]].find(([folder, file]) => [id, `@rightkit/${id}`].includes(manifestName(`${folder}/${file}`)))?.[0] ?? null;
      if (dir === null) throw new Error(`build named ${id}, which is neither a [workspace.${id}] of .gate.toml nor crates/${id} or packages/${id} with that name`);
    }
    if (dir === "." || dir === "") root = true;
    else folders.push(dir.replace(/\/+$/, ""));
  }
  return root ? null : folders;
}

/** True when a failure names packages or crates and none of them is in a named folder: it stops that unit's publish, not this build. */
export function ofAnotherUnit(failure, folders) {
  const text = `${failure.file ?? ""} ${failure.problem ?? ""}`;
  const units = new Set();
  for (const m of text.matchAll(/@rightkit\/([a-z0-9][a-z0-9-]*)/g)) units.add(`packages/${m[1]}`);
  for (const m of text.matchAll(/\b(packages|crates)\/([A-Za-z0-9][\w.-]*)/g)) units.add(`${m[1]}/${m[2]}`);
  for (const m of text.matchAll(/\bci\/consumers\/npm\/([a-z0-9][a-z0-9-]*)/g)) units.add(`packages/${m[1]}`);
  if (!units.size) return false;
  return ![...units].some((unit) => folders.some((folder) => unit === folder || unit.startsWith(`${folder}/`) || folder.startsWith(`${unit}/`)));
}

export const FILE_SCANNERS = Object.freeze(new Set(["file-url", "suite-updater-key", "engine-record-store", "suite-key-literal", "qa-platform", "scenario-skip", "ffmpeg-release-escape", "secret-scan"]));
const within = (folder, root) => folder === root || folder.startsWith(`${root}/`);
const unitOf = (file) => /^(?:crates|packages)\/[^/]+(?=\/)/.exec(file)?.[0] ?? null;

/** The rules a build that named `folders` runs. No folders: every rule, as given. */
export function rulesFor(rules, folders) {
  if (!folders) return rules;
  const mine = (file) => { const unit = unitOf(file); return unit === null || folders.some((folder) => within(unit, folder) || within(folder, unit)); };
  return rules.map((rule) => (FILE_SCANNERS.has(rule.id) ? { ...rule, run: (input) => rule.run({ ...input, files: input.files.filter(mine) }) } : rule));
}

// Local Gate checks the current source. Keep artifact/version and workflow guards
// using its explicit content range, but do not treat a local build as a push.
const SOURCE_RANGE_RULES = new Set(["published-manifest-frozen", "published-contents-frozen"]);
export function sourceRulesFor(base, rules = RULES) {
  return rules.map((rule) => SOURCE_RANGE_RULES.has(rule.id)
    ? { ...rule, run: (input) => rule.run({ ...input, range: contentRange(input.repo, base, input.commit) }) }
    : rule.id === "lint-waiver-added" ? { ...rule, run: (input) => rule.run({ ...input, sourceBase: base }) }
      : rule);
}

/** `snapshot`: a directory that already holds the commit's files; without it they are exported to a throwaway one. */
export async function main(argv, { out = console.log, err = console.error, snapshot = null, folders = null, sourceBase = null } = {}) {
  const arg = (flag) => { const i = argv.indexOf(flag); return i >= 0 ? argv[i + 1] : undefined; };
  if (argv.includes("--list")) { for (const rule of RULES) out(`${rule.id} (${rule.gap})`); return 0; }
  const only = arg("--only")?.split(",").filter(Boolean) ?? null;
  const unknown = only?.filter((id) => !RULES.some((rule) => rule.id === id)) ?? [];
  if (unknown.length) { err(`preflight: unknown rule(s): ${unknown.join(", ")} (see --list)`); return 2; }
  const worktree = argv.includes("--worktree");
  if (worktree && argv.includes("--commit")) { err("preflight: --worktree and --commit are exclusive"); return 2; }
  const repo = path.resolve(arg("--repo") ?? REPO);
  const started = Date.now();
  const root = snapshot && !worktree ? path.resolve(snapshot) : fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "rk-preflight-"));
  try {
    let commit, files;
    try {
      if (worktree) { ({ files } = exportWorktree(repo, root)); commit = "HEAD"; }
      else {
        commit = resolveCommit(repo, arg("--commit") ?? "HEAD");
        files = snapshot ? listCommitFiles(repo, commit) : exportCommit(repo, commit, root);
      }
    } catch (error) { err(`preflight: ${error.message}`); return 2; }
    const rules = rulesFor(sourceBase ? sourceRulesFor(sourceBase) : RULES, folders);
    const { failures: all, notes } = runRules({ root, commit, files, repo, only, rules });
    for (const f of notes) { out(`note ${f.rule} (${f.gap}): ${f.problem}`); if (f.fix) out(`     to settle it: ${f.fix}`); }
    // A build that names its workspaces is stopped only by what is about them or about no unit at all (OD-31).
    const failures = folders ? all.filter((failure) => !ofAnotherUnit(failure, folders)) : all;
    for (const f of failures) { out(`FAIL ${f.rule} (${f.gap}): ${f.problem}`); if (f.fix) out(`     fix: ${f.fix}`); }
    if (failures.length < all.length) out(`preflight: ${all.length - failures.length} problem(s) in units this build did not name were left out; run \`node scripts/preflight.mjs\` before a merge`);
    const what = `${worktree ? "the files on disk" : commit.slice(0, 12)}: ${(only ?? RULES).length} rules in ${((Date.now() - started) / 1000).toFixed(1)}s`;
    if (failures.length) { err(`preflight: ${failures.length} problem(s) in ${what}`); return 1; }
    out(`preflight: passed ${what}`);
    return 0;
  } finally {
    if (root !== (snapshot && path.resolve(snapshot))) fs.rmSync(root, { recursive: true, force: true });
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exit(await main(process.argv.slice(2)));
}

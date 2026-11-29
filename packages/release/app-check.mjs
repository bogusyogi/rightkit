// The app check: step 1 of docs/PIPELINE-ARCHITECTURE.md for any repository that uses RightKit, shipped in @rightkit/release so an
// app runs it without a RightKit checkout (`rightkit-gate check`, `right-release check`, and the start of every
// right-release command that builds or ships; see CHECKED_COMMANDS). RightKit's own scripts/preflight.mjs imports these rules and
// adds the ones that police RightKit itself.
//
// It reads one commit or captured tree (or, for a compile, the tree on disk: `--worktree`), exported by git alone (ls-tree and
// cat-file, no tar and no archive, so Windows depends on no tar on PATH), and reports every finding in one run, each with rule,
// file, reason and fix. No network, no cargo, no pnpm, no compile, no broker, no environment, no repository code. A rule that throws
// is a FAIL, never a pass. Nothing is written to the repository.
//
//   eol-policy       G04  a committed blob has CRLF where .gitattributes says eol=lf (every checkout shows it modified;
//                         byte-compared and hashed copies differ on Windows)
//   file-url         G12  the .pathname of a URL built from import.meta.url used as a path: wrong on Windows; use fileURLToPath
//   retired-alias    P11  an invocation of `rightkit`, the retired name of the RustRight client (rustright#91), outside
//                         history; scripts/retire-rightkit-alias.mjs rewrites them (in a RightKit checkout)
//   qa-platform      G13  a Rust `"platform:<x>"` requirement that is not darwin or windows, the words rightkit-qa emits (it skips forever)
//   test-harness     G14  a Cargo.toml [[test]] whose file defines `fn main(` but lacks `harness = false` (libtest ignores it: 0 tests)
//   scenario-skip    G15  a `.scenario(` test that prints SKIP and returns: a skip that reports green
//   release-config   G16  right-release.config.json (or a legacy .mjs): a provider publish-update.mjs refuses, an updater keyFile, an
//                         undefined Cargo profile, JSON right-release cannot load
//   skip-checks      G17  a package.json script that runs right-release with --skip-checks
//   qa-dev-server    G18  a package.json qa* script that runs `tauri dev` (QA would test the dev server, not the app)
//   ffmpeg-release-escape G19 `allow_in_release_builds` or a use of `DevFfmpeg::unverified` (call or path) in non-test Rust
//                         outside crates/rightkit-ffmpeg (an item or file gated on feature "dev-overrides" is excused)
//   switches-inventory G20 a right-release.config.json (or .mjs) directory without a switches.json (or its releaseSwitches.inventory)
//   speech-link      G21  `import Speech` anywhere under swift/RightKitSwift/Sources or Tests (Apple Speech is removed, rightkit#978;
//                         the LinkProbes control fixture is the one sanctioned import)
//   e2e-under-cargo-test G22 `cargo test|run|nextest` (also as `rustright cargo`, or the retired `rightkit`) that runs an end-to-end
//                         crate (rightkit-qa driver modules) in the broker without --no-run: it holds the compile slot for the whole run
//   scratch-checkout G23  (compile tier) a script under scripts/, packages/release/ or ci/ that runs `git clone`, `git worktree add`, a checkout
//                         outside the repository, or `git archive` beside a build command, unless named in ci/gate.config.json
//                         scratchCheckoutAllowlist with an issue link and a reason (rightkit#1221)
//   trust-policy-exclude G24 (release tier) a pnpm trustPolicyExclude entry for @rightkit/* other than the one generated selector "@rightkit/*"
//                         (a per-version or hand-written entry; rightkit#1476)
//   commit-citations G28  (release tier) a commit this push adds that cites no issue, or changes code without a `Contract: <file>#<section>`
//                         line (rightkit#1268); no baseline excuses it
//   lint-waiver-added G30 (compile tier) a Rust file holding more lint waivers (allow/expect attributes, cfg_attr waivers, [lints] "allow",
//                         lint-disabling rustflags) than at the merge-base with origin/main (first parent for a commit already there); rightkit#1830
//
// Early checks (early-checks.mjs; Adrian, 30 Nov 2026: Class A runs first and fully, before any compile). Four refusals the build used to find only
// after compiling; none runs a compiler, cargo, git or the network:
//   version-already-sealed   EC-01 (release tier) the app's version already has a sealed set from a different commit (release-state.mjs's package-stage refusal)
//   sign-receipt-in-snapshot EC-02 (release tier) a sign.receipt, sign.installerReceipt or notarize.receipt path inside the snapshot (build-release.mjs's sealing refusal)
//   qa-runner-pin-mismatch   EC-03 (compile tier) the release config's qa.version (a managed runner) is not admitted by a rightkit-qa requirement in the app's Cargo manifests
//   lint-table-not-adopted   EC-04 (compile tier) Rust without @rightkit/lint declared and installed, or Cargo lint tables / clippy.toml short of its rules/rust.toml
//   rightkit-pin-behind-feed EC-05 (compile tier) direct @rightkit/* or rightkit-* pins behind the bundled RightKit feed latest
//   preseal-script-missing   EC-06 (compile tier) literal preSeal script path missing from committed files
//
// Suite trust roots (lane C3; logic in suite-trust-roots.mjs). The licence and updater public keys have one owner,
// contracts/right-suite-api.v1.json (generated into suite-api.generated.mjs):
//   suite-key-literal C3-04  the licence public key pasted as a byte array, 64 hex digits or base64, or the updater key text outside
//                         a tauri.conf.json, in a non-test file
//   suite-updater-key C3-14  a tauri*.conf.json plugins.updater.pubkey that is not a copy of a contract key (missing, a placeholder,
//                         another key, or an unparseable file)
//   engine-record-store C3-05 a call to from_record_store outside crates/rightkit-license: the owner binary hands the engine a
//                         snapshot through rightkit_credentials::handoff instead
// The shell contract (shell-contract.mjs, SHELL_CONTRACT_RULES, appended after e2e-under-cargo-test) reads an app's Tauri config, capabilities,
// Rust and renderer sources:
//   shell-window-hidden      SC-R1  a startup window of any platform config that is not `visible: false`
//   shell-plugin-order       SC-R2  the shell plugin installed from setup, or after a non-QA plugin
//   shell-handler            SC-R3  an invoked rk_shell_* command that no handler registers
//   shell-csp                SC-R4  a CSP without default-src 'self', frame-ancestors 'none', connect-src, or with script unsafe-inline/eval
//   shell-grants             SC-R5  a core:window:allow-* grant that the shell's own window command mirrors
//   qa-window-label          SC-R6  the shell's main_label, the QA Control's window and the created windows disagree
//   devtools-declaration     SC-R7  the five DevTools declaration sites (config, allow-list, Cargo feature, ACL manifest, runtime policy) disagree
//   shell-lifecycle-external SC-R8  lifecycle_only() in an app that also opens an external webview (hardening and navigation policy are off)
//   legal-receipt-native     SC-R9  an Onboarding legal gate whose receipt is not the native service
// The consumer input contracts (consumer-input-contracts.mjs, CONSUMER_INPUT_RULES, appended after the shell contract) read workflow YAML,
// JSON and Markdown as data for inputs a committed tree declares but a later step cannot reach:
//   checkout-step-input      CA-07  a workflow step reads a tracked path its job's cone-mode sparse checkout does not materialize
//   source-relation          CA-09  a value in one committed file names a row another committed file does not have (SOURCE_RELATIONS
//                                   plus an app's .rightkit/source-relations.json)
//   checkout-longpaths       CA-11  a GitHub-hosted Windows job checks out tracked paths over the Win32 limit without Git long paths
// Legion's semantic catalog and provenance contracts (legion-semantic-contracts.mjs, LEGION_SEMANTIC_RULES, after the consumer source contracts; each
// applies only to a tree holding its Legion producer or data file):
//   legion-schema-projection LG-02  a schema Legion's generator byte-compares that .gitattributes leaves to eol conversion, or whose
//                                   enum is not the code-owned Rust list it projects
//   legion-legacy-tokens     LG-03  a legacy token in a path or file that src/config/naming-legacy-allowlist.json does not classify
//                                   with its exact occurrence count
//   legion-retirement-ledger LG-04  a ledger-surface file deleted after c1d80c9d with no docs/provenance/retirements.md row
//   legion-authority-body    LG-05  an agent card without its doctrine (and, for a variant, roster) body verbatim
// Consumer semantic policy (consumer-policy.mjs, CONSUMER_POLICY_RULES, after Legion's semantic contracts) reads an app's own declared contracts from
// .rightkit/consumer-policy.json, as data: retired-token, route-deny-policy, layer-reach and spec-route-parity (CA-13).
// Sealed source closures (source-closure-rules.mjs, SOURCE_CLOSURE_RULES, after the shell contract):
//   source-closure           SF-01  a committed JSON record { sourceClosure: { sources: { path: sha256 }, digest } } whose sources are
//                                   missing or changed since sealing, or whose digest does not cover them (normalised digests are
//                                   declared in .rightkit/source-closures.json)
// The ownership class rules (ownership-class-rules.mjs, OWNERSHIP_CLASS_RULES, appended last; code is placed by class, never by
// consumer count):
//   mandatory-foundation     OW-05  an app (root rightkit-mandatory.json, or a release config that ships a desktop app) whose profile
//                                   requires a foundation owner (ownership-mandatory-set.json) it does not use, that selects an unknown
//                                   or unratified profile, that has no declaration, or that excuses a row without a ratified ruling
//   ownership-exceptions     OW-06  a .rightkit/ownership-exceptions.json entry without capability, package, reason, owner, approvedBy,
//                                   date, expires and a RightKit issue, past its expires date (never baselineable), or that no
//                                   ratified ruling (appAmendments.<app>.exceptions) covers
//
// Ratchet: findings that exist today may be listed so they print as KNOWN and do not fail; an unlisted finding fails; a listed
// identity (`${rule}|${file}|${subject}`, no line numbers) that is gone fails as STALE, so the list only shrinks. The baseline is
//   1. --baseline <file>, which must exist; else
//   2. the app's own .rightkit/app-check-baseline.json, read from the checked tree: { schema: 1, known: [{ id, issue, added, sunset }] }.
//      The rule for an entry (APP_BASELINE_RULE; a baseline that breaks it is exit 2, naming the entry): `issue` names the issue that
//      tracks it and is not empty; `added` and `sunset` are real dates, YYYY-MM-DD, UTC; `added` is not later than today; `sunset`
//      is not before `added` and at most 90 days (APP_BASELINE_MAX_DAYS) after it. So an entry silences its finding for at most 90
//      days, the date it counts from cannot be pushed into the future, and renewing one means editing it in a commit. An entry past
//      its sunset date is no longer tolerated and fails as EXPIRED, with its finding. An entry that grew the baseline (absent at the
//      merge-base with origin/main) needs `approvedBy`, a person and never an agent, and an issue link, else it fails as UNAPPROVED
//      (rightkit#1251; with no origin/main to anchor to the run prints a NOTE and cannot judge growth); else
//   3. RightKit's central ci/app-check-baseline.json ({ known: { "<repo>": ["<identity>", ...] } }), only when this module is loaded
//      from a RightKit checkout; an installed package has none (its entries keep their own contract: identities only, no dates).
// --print-baseline prints the current identities for a person to paste; the check never writes any baseline.
//
// Exit 0: every rule passed. 1: at least one FAIL, STALE or EXPIRED. 2: the check itself could not run.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "./background-process.mjs";
import { LEGION_SEMANTIC_RULES } from "./legion-semantic-contracts.mjs";
import { CONSUMER_INPUT_RULES } from "./consumer-input-contracts.mjs";
import { CONSUMER_CONTRACT_RULES } from "./consumer-contracts.mjs";
import { OWNERSHIP_CLASS_RULES } from "./ownership-class-rules.mjs";
import { SOURCE_CLOSURE_RULES } from "./source-closure-rules.mjs";
import { SHELL_CONTRACT_RULES } from "./shell-contract.mjs";
import { neutralIgnored } from "./stage-ledger.mjs";
import { waiverKindOf, waiversIn } from "./lint-waivers.mjs";
import { CONSUMER_SOURCE_RULES } from "./consumer-source-contracts.mjs";
import { CONSUMER_POLICY_RULES } from "./consumer-policy.mjs";
import { engineRecordStore, suiteKeyLiteral, suiteUpdaterKey } from "./suite-trust-roots.mjs";
import { EARLY_CHECK_RULES } from "./early-checks.mjs";
import { guardVerdict } from "./guard-verdict.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const readText = (root, rel) => { try { return fs.readFileSync(path.join(root, rel), "utf8"); } catch { return null; } };
export const readJson = (root, rel) => { const text = readText(root, rel); try { return text === null ? null : JSON.parse(text); } catch { return null; } };

// git's repository-location variables are dropped from every git call: a hook runs with some of them set, and `--repo` must
// mean the repository it names (the worktree export sets its own GIT_INDEX_FILE).
const GIT_LOCATION = /^GIT_(?:DIR|WORK_TREE|INDEX_FILE|COMMON_DIR|PREFIX|OBJECT_DIRECTORY|ALTERNATE_OBJECT_DIRECTORIES|NAMESPACE)$/i;
const gitEnv = (extra = {}) => ({ ...Object.fromEntries(Object.entries(process.env).filter(([key]) => !GIT_LOCATION.test(key))), ...extra });

function git(args, { cwd, input, env = gitEnv(), encoding = "utf8", maxBuffer = 512 * 1024 * 1024 } = {}) {
  const r = spawnSync("git", args, { cwd, input, env, encoding, maxBuffer });
  if (r.error || r.status !== 0) throw new Error(`git ${args.join(" ")} failed: ${r.error?.message ?? String(r.stderr).trim()}`);
  return r.stdout;
}

// Read-only git lookups that several rules ask with the same words in the same folder (the object type of the checked commit, its merge-base with
// origin/main) start once per process: the answer, or the error, is remembered. GATE-CONTRACT GC-A27 NN08 refuses a run that starts the same program
// with the same arguments in the same folder twice (0.6.91 acceptance, 27 Nov: `git merge-base <commit> origin/main` from baselineAtMergeBase and
// lint-waiver-added's anchor). Only these two lookups are remembered; nothing that writes or depends on the working files is.
const gitLookups = new Map();
function gitLookup(args, { cwd }) {
  const key = JSON.stringify([cwd, args]);
  if (!gitLookups.has(key)) { try { gitLookups.set(key, { out: git(args, { cwd }) }); } catch (error) { gitLookups.set(key, { error }); } }
  const hit = gitLookups.get(key);
  if (hit.error) throw hit.error;
  return hit.out;
}

/** The git top-level directory of `dir`, or null when it is not inside a work tree. */
export function repoRoot(dir) {
  const r = spawnSync("git", ["rev-parse", "--show-toplevel"], { cwd: dir, env: gitEnv(), encoding: "utf8" });
  return r.error || r.status !== 0 || !String(r.stdout).trim() ? null : path.resolve(String(r.stdout).trim());
}

// ---- rules: each returns [{ problem, fix? }] -----------------------------------------------------------------------------

function eolPolicy({ root, commit, repo = process.cwd() }) {
  // CR-bearing text blobs of the commit, then the commit's own attributes (the exported tree holds its .gitattributes).
  const grep = spawnSync("git", ["grep", "-z", "-l", "-I", "-e", "\r", commit, "--"], { cwd: repo, env: gitEnv(), encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (grep.error) throw new Error(`git grep failed: ${grep.error.message}`);
  if (grep.stderr.trim()) throw new Error(`git grep failed: ${grep.stderr.trim()}`);
  if (grep.status === 1) return []; // git grep: 1 = no match
  if (grep.status !== 0) throw new Error(`git grep failed with status ${grep.status}`);
  const files = grep.stdout.split("\0").filter(Boolean).map((f) => f.slice(commit.length + 1));
  // `-text` (or binary) turns conversion off whatever `eol` says: those bytes are kept as committed (pinned evidence, licence texts).
  const attrs = git(["--work-tree", root, "check-attr", "-z", "--stdin", "text", "eol"], { cwd: repo, input: files.join("\0") }).split("\0");
  const seen = new Map();
  for (let i = 0; i + 2 < attrs.length; i += 3) seen.set(attrs[i], { ...seen.get(attrs[i]), [attrs[i + 1]]: attrs[i + 2] });
  const eligible = [...seen].filter(([, a]) => a.eol === "lf" && a.text !== "unset").map(([file]) => file);
  // A CR alone is not CRLF. Read committed bytes, not checkout bytes, after attribute filtering.
  const bad = eligible.filter((file) => git(["cat-file", "blob", `${commit}:${file}`], { cwd: repo, encoding: null }).includes(Buffer.from("\r\n")));
  return bad.length ? [{
    problem: `${bad.length} file(s) committed with CRLF although .gitattributes says eol=lf (a fresh checkout shows them modified; hashed and byte-compared copies differ on Windows): ${bad.join(", ")}`,
    fix: `git add --renormalize -- ${bad.join(" ")} && git commit`,
  }] : [];
}

// The RustRight client's subcommands as the retired `rightkit` alias took them (rustright crates/rustright-cli/src/cli.rs).
const ALIAS_SUBCOMMANDS = "cargo|rustc|rustdoc|run|build|owns|status|attach|cancel|list|quiet|queue|prune|deps|profiles|forecast-report|resume-admission|pause-admission|remote|cutover|storage|verify-receipt";
// Each form is [pattern, replacement] or [pattern, replacement, { unlessRetired, lineMust }]: `unlessRetired` spares a line that
// says "retired", where code names the old client on purpose to refuse it (`if (name === "rightkit") refuse("R1-retired-client")`);
// `lineMust` limits a form to lines that also match it (a ternary needs its `?`, so JSON's `"kind": "rightkit"` is data).
// Forms match across lines (a multi-line argv array), so the rule reads whole files, not lines.
const ALIAS_FORMS = [
  // rightkit cargo ..., `rightkit status <id>` (never rightkit-qa, @rightkit/..., .../rightkit, or "rightkit build-control")
  [new RegExp(`(^|[^-./@A-Za-z0-9_$])rightkit(?= (?:${ALIAS_SUBCOMMANDS})(?![-\\w]))`, "gm"), "$1rustright"],
  // ["rightkit", "cargo", ...], its quoting variants, one element per line, and the [command, [args]] pair ["rightkit", ["cargo", ...]]
  [new RegExp(`([\\[(]\\s*)(["'\`])rightkit\\2(?=\\s*,\\s*(?:\\/\\/[^\\n]*\\n\\s*)*(?:\\[\\s*)?["'\`](?:${ALIAS_SUBCOMMANDS})["'\`])`, "g"), "$1$2rustright$2"],
  // the same inside an escaped string (a TOML fixture in a Rust or JS literal): [\"rightkit\", \"cargo\", ...]
  [new RegExp(`([\\[(]\\s*)\\\\(["'])rightkit\\\\\\2(?=\\s*,\\s*\\\\["'](?:${ALIAS_SUBCOMMANDS})\\\\["'])`, "g"), "$1\\$2rustright\\$2"],
  // vec!["rightkit".into(), "cargo".into(), ...] and .to_string() / .to_owned()
  [new RegExp(`([\\[(]\\s*)(["'])rightkit\\2(\\.(?:into|to_string|to_owned)\\(\\))(?=\\s*,\\s*["'](?:${ALIAS_SUBCOMMANDS})["'])`, "g"), "$1$2rustright$2$3"],
  // run("rightkit", ...), spawn("rightkit", ...), execFileSync("rightkit", ...), which("rightkit"), Command::new("rightkit")
  [/\b(run|spawn|spawnSync|execFile|execFileSync|execa|resolveCommand|which|Command::new)\((["'])rightkit\2/g, "$1($2rustright$2"],
  // the Windows shim by name: "rightkit.cmd", `...\agent-bin\rightkit.cmd cargo ...`
  [/(["'])rightkit\.(cmd|exe)\1/g, "$1rustright.$2$1"],
  [new RegExp(`(^|[^-./@A-Za-z0-9_$])rightkit\\.(cmd|exe)(?= (?:${ALIAS_SUBCOMMANDS})(?![-\\w]))`, "gm"), "$1rustright.$2"],
  // isWindows ? "rustright.cmd" : "rightkit" (the POSIX half of the same shim choice)
  [/(["'])rustright\.cmd\1(\s*:\s*)(["'])rightkit\3/g, "$1rustright.cmd$1$2$3rustright$3"],
  // { cmd: "rightkit", args: [...] } in a release config
  [/\bcmd:(\s*)(["'])rightkit\2/g, "cmd:$1$2rustright$2"],
  // a command compared by name: `command === "rightkit"` (a Windows .cmd mapping), `argv0 == "rightkit"`
  [/\b(command|cmd|program|bin|binary|exe|executable|tool|base|first|client|argv0)(\s*(?:===?|!==?)\s*)(["'])rightkit\3/g, "$1$2$3rustright$3", { unlessRetired: true }],
  // the POSIX half of a platform choice: `win32 ? (env.ComSpec ?? "cmd.exe") : "rightkit"`, `isWin ? "x" : "rightkit"`
  [/(\)|["'])(\s*:\s*)(["'])rightkit\3(?=\s*[;,)\n])/g, "$1$2$3rustright$3", { lineMust: /\?/ }],
  // a named command constant: `const CARGO_COMMAND = "rightkit"`, `const BROKER: &str = "rightkit"` (RETIRED_* names are refusals)
  [/\b((?![A-Z0-9_]*RETIRED)[A-Z][A-Z0-9_]*(?:COMMAND|CMD|BIN|BINARY|PROGRAM|EXE|CLI|BROKER|CLIENT))(\s*(?::\s*&(?:'static\s+)?str\s*)?=\s*)(["'])rightkit\3/g, "$1$2$3rustright$3", { unlessRetired: true }],
  // PowerShell and shell lookups and calls: `Get-Command rightkit`, `& rightkit @args`, `which rightkit`, `command -v rightkit`
  [/\b(Get-Command|which|where(?:\.exe)?|command -v)(\s+)rightkit\b(?![-.\w])(?=\s*(?:$|[)|;&>"'`\]]|-ErrorAction))/gm, "$1$2rustright"],
  [/(^|[\s(;{`])&(\s+)rightkit\b(?![-.\w])/gm, "$1&$2rustright"],
  // a per-tool table keyed by the client: `{ rightkit: ["cargo", "--version"] }`
  [/(^|[{,\s])rightkit(\s*:\s*\[)/gm, "$1rustright$2"],
];
/** History and byte-pinned content the alias may stay in: what was run then, or bytes a hash or review binds. */
export const RETIRED_ALIAS_EXEMPT = /(^|\/)CHANGELOG\.md$|^docs\/(audits|plans|archive)\/|(^|\/)(evidence|release-evidence|receipts?|fixtures?|vendor)\/|adr-\d+-evidence\/|\.evidence\/|\d{4}-\d{2}-\d{2}|(^|\/)(handoffs?|handovers?|reports?|results|experiments|reviews|research|mockups|archive|incidents?|spikes)\/|[^/]*evidence[^/]*\/|\.(jsonl|log|patch|diff)$|\.receipt\.json$|(^|\/)SHA256SUMS$|^ci\/consumers\/|^packages\/ax\/plugin\/schemas\/|^scripts\/embed-export\/|msix-repair-guard\.ps1$|\.lock$|^scripts\/(preflight|preflight\.test|retire-rightkit-alias)\.mjs$|^packages\/release\/app-check(\.test)?\.mjs$/;

/** A file generated from other sources (AGENTS.md from docs/agent-rules/): its sources are what is checked and edited. */
export const isGeneratedFile = (text) => /^\s*(?:<!--|\/\/|#)\s*GENERATED FILE\. Do not hand-edit\./.test(String(text).slice(0, 300));

const lineAt = (text, offset) => text.slice(text.lastIndexOf("\n", offset - 1) + 1, (text.indexOf("\n", offset) + 1 || text.length + 1) - 1);

/** `text` with every invocation of the retired alias renamed to `rustright`, how many there were, and the 1-based line of each. */
export function retireAliasText(text) {
  let count = 0;
  let out = text;
  const lines = new Set();
  const matches = [];
  for (const [pattern, replacement, { unlessRetired = false, lineMust = null } = {}] of ALIAS_FORMS) {
    const hits = [];
    out = out.replace(pattern, (...m) => {
      const offset = m.at(-2);
      const whole = m.at(-1);
      const line = lineAt(whole, offset);
      if ((unlessRetired && /retired/i.test(line)) || (lineMust && !lineMust.test(line))) return m[0];
      count += 1;
      // The line is counted in `whole`, the string this form is replacing in: earlier forms changed lengths, never line breaks,
      // so a line number there is the line number in the original text, while an offset into `text` would drift.
      const at = whole.slice(0, Math.max(0, offset + m[0].search(/rightkit/))).split("\n").length;
      hits.push(at);
      matches.push({ line: at, text: m[0] });
      return replacement.replace(/\$(\d)/g, (_, i) => m[Number(i)] ?? "");
    });
    for (const at of hits) lines.add(at);
  }
  return { text: out, count, lines: [...lines].sort((a, b) => a - b), matches };
}

/** Exact-line exceptions to P11: `{"exceptions": [{"file", "line", "reason"}]}`; an entry without a reason or that is malformed is a finding. */
export const RETIRED_ALIAS_EXCEPTIONS = ".rightkit/retired-alias-exceptions.json";
function readAliasExceptions(root, out) {
  let raw;
  try { raw = fs.readFileSync(path.join(root, RETIRED_ALIAS_EXCEPTIONS), "utf8"); } catch { return []; }
  let list;
  try { list = JSON.parse(raw).exceptions; } catch (error) { out.push({ problem: `${RETIRED_ALIAS_EXCEPTIONS} is not valid JSON (${error.message})`, fix: "fix the file" }); return []; }
  if (!Array.isArray(list)) { out.push({ problem: `${RETIRED_ALIAS_EXCEPTIONS} has no "exceptions" array`, fix: "list {file, line, reason} entries" }); return []; }
  return list.filter((e, i) => {
    const ok = e && typeof e.file === "string" && typeof e.line === "string" && typeof e.match === "string" && e.match.length > 0 && e.line.includes(e.match) && typeof e.reason === "string" && e.reason.trim().length >= 10;
    if (!ok) out.push({ problem: `${RETIRED_ALIAS_EXCEPTIONS} entry ${i} needs file, the exact line text, the exact matched text on it and a reason of 10+ characters`, fix: "complete or remove the entry" });
    return ok;
  });
}

function retiredAlias({ root, files }) {
  const out = [];
  const aliasExceptions = readAliasExceptions(root, out);
  for (const file of files) {
    if (RETIRED_ALIAS_EXEMPT.test(file) || file === RETIRED_ALIAS_EXCEPTIONS) continue; // the exceptions list quotes the lines it spares
    let bytes;
    try { bytes = fs.readFileSync(path.join(root, file)); } catch { continue; }
    if (bytes.includes(0) || !bytes.includes("rightkit") || isGeneratedFile(bytes.toString("utf8"))) continue;
    // A line that must keep the old name (a wire-stable string, a test of the retirement itself) is listed by its exact text in the
    // checked repository's .rightkit/retired-alias-exceptions.json with a reason; any edit to that line makes it a finding again.
    const textLines = bytes.toString("utf8").split("\n");
    // An exception spares one match (`match`, the exact matched text) on one line (`line`, its exact full text) that occurs exactly
    // once in the file: another match on the same line, a second copy of the line, or any edit stays a finding.
    const lineOf = (n) => textLines[n - 1]?.replace(/\r$/, "");
    const mine = aliasExceptions.filter((e) => e.file === file);
    // One entry spares one occurrence: its line occurs once in the file and that line has exactly one match with that text.
    const all = retireAliasText(bytes.toString("utf8")).matches;
    const spared = (m) => mine.some((e) => e.line === lineOf(m.line) && e.match === m.text
      && textLines.filter((l) => l.replace(/\r$/, "") === e.line).length === 1
      && all.filter((o) => o.line === m.line && o.text === m.text).length === 1);
    const hits = [...new Set(all.filter((m) => !spared(m)).map((m) => m.line))].sort((a, b) => a - b);
    if (hits.length) out.push({ problem: `${file}:${hits.slice(0, 8).join(",")}${hits.length > 8 ? ",…" : ""} invokes \`rightkit\`, the retired name of the RustRight client`, fix: "use rustright (node <rightkit>/scripts/retire-rightkit-alias.mjs --repo <this repository> rewrites them all)" });
  }
  return out;
}

const FILE_URL_PATHNAME = /new URL\((?:[^()]|\([^()]*\))*import\.meta\.url\s*\)\s*\.pathname/g;
function fileUrls({ root, files }) {
  const out = [];
  for (const file of files) {
    if (!/\.(?:mjs|cjs|js|ts|mts|cts|tsx)$/.test(file) || file.startsWith("vendor/") || file.includes("/node_modules/") || file === "scripts/preflight.mjs") continue;
    const text = readText(root, file);
    if (!text || !text.includes("import.meta.url")) continue;
    for (const m of text.matchAll(FILE_URL_PATHNAME)) {
      const line = text.slice(0, m.index).split("\n").length;
      out.push({ problem: `${file}:${line} turns a file URL into a path with .pathname (C:\\ becomes /C:/ and spaces become %20 on Windows)`, fix: `use fileURLToPath(new URL(..., import.meta.url)) from node:url` });
    }
  }
  return out;
}

// ---- G13-G22: app defects found from files alone ----------------------------------------------------------------------------
// Each finding is { problem, fix, file, subject }; `${rule}|${file}|${subject}` (no line numbers, so an edit above it does not
// change it) is its identity in ci/app-check-baseline.json.
const SKIPPED_TREE = /(^|\/)(node_modules|vendor|target)\//;
const scanned = (file) => !SKIPPED_TREE.test(file);
const lineOf = (text, offset) => text.slice(0, offset).split("\n").length;
/** `text` with every whole-line `//` comment blanked, offsets and line numbers kept (a URL inside a string is untouched). */
const blankComments = (text) => text.replace(/^[ \t]*\/\/.*$/gm, (m) => " ".repeat(m.length));
const rustFiles = (files) => files.filter((f) => f.endsWith(".rs") && scanned(f));
// The release config: the data config (right-release.config.json, M24) or a legacy module (right-release.config.mjs) not yet moved.
const configFiles = (files) => files.filter((f) => /(^|\/)right-release\.config\.(?:mjs|json)$/.test(f) && scanned(f));
const isJsonConfig = (file) => file.endsWith(".json");
/** Every `[key, value, parentKey]` of a parsed JSON value, depth first (the walk the JSON release config rules read). */
function* jsonEntries(node, parentKey = null) {
  if (Array.isArray(node)) { for (const item of node) yield* jsonEntries(item, parentKey); return; }
  if (!node || typeof node !== "object") return;
  for (const [key, value] of Object.entries(node)) { yield [key, value, parentKey]; yield* jsonEntries(value, key); }
}
/** The offset of the first `"key"` in JSON text that is followed by `:` (a key, not a string value), else 0. */
const jsonKeyOffset = (text, key) => Math.max(0, text.search(new RegExp(`"${key.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}"\\s*:`)));
const dirOf = (file) => path.posix.dirname(file);

// G13: rightkit-qa's util::platform() emits "darwin" or "windows"; a requirement spelled any other way never matches, so the
// test skips on every host and nobody sees it (HeardRight tauri-app-next/qa-e2e/tests/installed_app_ax.rs "platform:macos").
function qaPlatform({ root, files }) {
  const out = [];
  for (const file of rustFiles(files)) {
    const text = readText(root, file);
    if (!text || !text.includes("platform:")) continue;
    // A requirement is an element of a requires list (after `[` or `,`), never a JSON value (`"item": "platform:x"`).
    for (const m of blankComments(text).matchAll(/([\[,]\s*)"platform:([A-Za-z0-9_-]+)"/g)) {
      m.index += m[1].length; m[0] = m[0].slice(m[1].length); m[1] = m[2];
      if (m[1] === "darwin" || m[1] === "windows") continue;
      out.push({ file, subject: `platform:${m[1]}`, problem: `${file}:${lineOf(text, m.index)} requirement ${m[0]} never matches (rightkit-qa platform() is "darwin" or "windows"), so the test skips forever`, fix: `spell it "platform:darwin" or "platform:windows"` });
    }
  }
  return out;
}

/** The [[test]] tables of a Cargo manifest: { name, path, harness, line } (literal values only). */
export function cargoTestTargets(text) {
  const targets = [];
  let current = null;
  String(text ?? "").split("\n").forEach((raw, i) => {
    const line = raw.replace(/\s+#.*$/, "");
    if (/^\s*\[/.test(line)) {
      current = /^\s*\[\[test\]\]\s*$/.test(line) ? { name: undefined, path: undefined, harness: true, line: i + 1 } : null;
      if (current) targets.push(current);
      return;
    }
    if (!current) return;
    const kv = /^\s*([A-Za-z_-]+)\s*=\s*(.*?)\s*$/.exec(line);
    if (!kv) return;
    if (kv[1] === "name" || kv[1] === "path") current[kv[1]] = /^"([^"]*)"$/.exec(kv[2])?.[1];
    else if (kv[1] === "harness") current.harness = kv[2] !== "false";
  });
  return targets;
}

// G14: libtest runs #[test] functions and ignores a `fn main`, so a [[test]] target written as a program but left on the default
// harness passes with 0 tests (CodeRight engine/Cargo.toml installed_matrix_*). An ordinary #[test] file has no top-level main.
const TOP_LEVEL_MAIN = /^(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+main\s*\(/m;
function testHarness({ root, files }) {
  const out = [];
  for (const file of files.filter((f) => /(^|\/)Cargo\.toml$/.test(f) && scanned(f))) {
    const text = readText(root, file);
    if (!text || !text.includes("[[test]]")) continue;
    for (const t of cargoTestTargets(text)) {
      if (!t.harness || (!t.name && !t.path)) continue;
      const base = dirOf(file);
      const candidates = t.path ? [path.posix.join(base, t.path)] : [path.posix.join(base, "tests", `${t.name}.rs`), path.posix.join(base, "tests", t.name ?? "", "main.rs")];
      const source = candidates.map((c) => readText(root, c)).find((s) => s !== null);
      if (source === undefined || source === null || !TOP_LEVEL_MAIN.test(blankComments(source))) continue;
      out.push({ file, subject: t.name ?? path.posix.basename(t.path, ".rs"), problem: `${file}:${t.line} [[test]] ${t.name ?? t.path} defines fn main but does not set harness = false: cargo test runs it as a libtest target, ignores main and passes with 0 tests`, fix: "add harness = false to the [[test]] table, or turn main into #[test] functions" });
    }
  }
  return out;
}

// G15: in a `.scenario(` test, `println!("SKIP ...")` then `return;` ends the test green. A scenario that cannot run is a
// failure or an explicit, reviewed ignore (CutRight crates/cutright-ui-e2e/tests/*). The ordinal counts every SKIP print in the
// file, so fixing one does not renumber the others.
function scenarioSkip({ root, files }) {
  const out = [];
  for (const file of rustFiles(files)) {
    const text = readText(root, file);
    if (!text || !text.includes(".scenario(") || !text.includes("SKIP")) continue;
    const lines = text.split("\n");
    let ordinal = 0;
    lines.forEach((line, i) => {
      if (!/\be?println!\s*\(\s*"SKIP/.test(line) || /^\s*\/\//.test(line)) return;
      ordinal += 1;
      if (!lines.slice(i, i + 4).some((l) => /\breturn\s*;/.test(l))) return;
      out.push({ file, subject: `${file}#${ordinal}`, problem: `${file}:${i + 1} prints SKIP and returns inside a scenario test: the skip reports green`, fix: "fail the test (panic or assert) when the scenario cannot run, or mark it #[ignore = \"why\"] so the skip is counted" });
    });
  }
  return out;
}

/** The text of the `{...}` block that opens at `open` (braces in strings are not special-cased), or "" when unbalanced. */
function braceBlock(text, open) {
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    if (text[i] === "{") depth += 1;
    else if (text[i] === "}" && --depth === 0) return text.slice(open, i + 1);
  }
  return "";
}

/** `block` ("{ ... }") with every nested {...} blanked, so a regular expression over it sees the block's own keys only. */
function ownKeys(block) {
  let depth = 0;
  let out = "";
  for (const ch of block) {
    if (ch === "{") { depth += 1; out += depth === 1 ? ch : " "; }
    else if (ch === "}") { depth -= 1; out += depth === 0 ? ch : " "; }
    else out += depth === 1 || ch === "\n" ? ch : " ";
  }
  return out;
}

/** Whether the array literal that encloses `offset` holds a standalone "--" argument before it (a command line's program separator). */
function afterProgramSeparator(text, offset) {
  let depth = 0;
  let start = -1;
  for (let i = offset - 1; i >= 0; i--) {
    const ch = text[i];
    if (ch === "]") depth += 1;
    else if (ch === "[") { if (depth === 0) { start = i; break; } depth -= 1; }
  }
  return start >= 0 && /(["'])--\1\s*[,\]]/.test(text.slice(start, offset));
}

/** Profile names a Cargo manifest defines ([profile.<name>] and [profile.<name>.package...]). */
const cargoProfiles = (text) => new Set([...String(text ?? "").matchAll(/^\s*\[profile\.("[^"]+"|[A-Za-z0-9_-]+)/gm)].map((m) => m[1].replaceAll('"', "")));
const BUILTIN_PROFILES = new Set(["dev", "release", "test", "bench"]);
// The providers packages/release accepts: publish-update.mjs takes the first two for win and mac; the other two are the iOS
// (app-store-connect) and Android (google-play) lanes, whose configs sit in the same file.
const RELEASE_PROVIDERS = new Set(["r2-rightapps", "github-releases", "app-store-connect", "google-play"]);

/** Profiles the nearest workspace Cargo.toml above `dir` defines; with no manifest on the way up to the root, every manifest's. */
function profilesFor(root, files, dir) {
  let first = null;
  for (let d = dir; ; d = dirOf(d)) {
    const text = readText(root, d === "." ? "Cargo.toml" : `${d}/Cargo.toml`);
    if (text !== null) { first ??= text; if (/^\s*\[workspace\]/m.test(text)) return cargoProfiles(text); }
    if (d === ".") break;
  }
  if (first !== null) return cargoProfiles(first);
  return new Set(files.filter((f) => /(^|\/)Cargo\.toml$/.test(f) && scanned(f)).flatMap((f) => [...cargoProfiles(readText(root, f))]));
}

// G16: what a release config says that packages/release refuses later, minutes into a build: a provider publish-update.mjs does not
// know, an updater keyFile (sign-updater.mjs: "--key-file is removed"), a Cargo profile nothing defines (ScrapeRight release-iterate).
function releaseConfig({ root, files }) {
  const out = [];
  for (const file of configFiles(files)) {
    const raw = readText(root, file);
    if (raw === null) continue;
    const text = isJsonConfig(file) ? raw : blankComments(raw);
    const add = (kind, value, offset, why, fix) => out.push({ file, subject: `${kind}:${value}`, problem: `${file}:${lineOf(text, offset)} ${why}`, fix });
    const badProvider = (provider, offset) => add("provider", provider, offset, `distribution provider "${provider}" is refused by packages/release/publish-update.mjs (it takes r2-rightapps or github-releases)`, 'set provider: "r2-rightapps" (private) or "github-releases" (public)');
    const keyFile = (value, offset) => add("keyFile", value.slice(0, 60), offset, "updater keyFile: sign-updater.mjs refuses --key-file; updater keys come from the OS credential provider", "remove keyFile; the updater key is read from the credential store");
    const profiles = [];
    if (isJsonConfig(file)) {
      let config;
      try { config = JSON.parse(raw.replace(/^\uFEFF/, "")); } catch (error) {
        add("json", "invalid", 0, `is not valid JSON (${error.message}): right-release refuses to load it`, "fix the JSON; the release config is strict JSON (no comments or trailing commas)");
        continue;
      }
      for (const [key, value, parent] of jsonEntries(config)) {
        if (key === "provider" && parent === "distribution" && typeof value === "string" && !RELEASE_PROVIDERS.has(value)) badProvider(value, text.indexOf(JSON.stringify(value)));
        if (key === "keyFile" && parent === "updater") keyFile(JSON.stringify(value), jsonKeyOffset(text, "keyFile"));
        if (key === "profile" && (parent === "winPackage" || parent === "macPackage") && typeof value === "string") profiles.push([value, text.indexOf(JSON.stringify(value))]);
      }
    } else {
      // Only a `distribution` block's own provider is a publish-update provider; a nested object (windows.bootstrap.provider, the
      // bootstrap-installer channel) and a provider outside the block are not (rightkit#1290), exactly as the JSON branch reads it.
      for (const d of text.matchAll(/\bdistribution\s*[:=]\s*\{/g)) {
        const open = d.index + d[0].length - 1;
        const own = ownKeys(braceBlock(text, open));
        for (const m of own.matchAll(/\bprovider\s*:\s*(["'`])([^"'`]+)\1/g)) if (!RELEASE_PROVIDERS.has(m[2])) badProvider(m[2], open + m.index);
      }
      for (const m of text.matchAll(/\bupdater\s*:\s*\{/g)) {
        const block = braceBlock(text, m.index + m[0].length - 1);
        const key = /\bkeyFile\s*:\s*([^,\n}]+)/.exec(block);
        if (key) keyFile(key[1].trim(), m.index + key.index);
      }
    }
    // `--profile` after a standalone "--" argument belongs to the program cargo runs (xtask), not to cargo (rightkit#1290).
    const cargoArgument = (offset) => !afterProgramSeparator(text, offset);
    profiles.push(...[...text.matchAll(/(["'])--profile\1\s*,\s*(["'])([^"']+)\2/g)].filter((m) => cargoArgument(m.index)).map((m) => [m[3], m.index])
      .concat([...text.matchAll(/(["'])--profile=([^"']+)\1/g)].filter((m) => cargoArgument(m.index)).map((m) => [m[2], m.index]))
      .concat([...text.matchAll(/\bPROFILE\s*(?:\?\?|\|\|)\s*(["'])([^"']+)\1/g)].map((m) => [m[2], m.index])));
    if (profiles.length) {
      const defined = profilesFor(root, files, dirOf(file));
      for (const [name, offset] of profiles) {
        if (!BUILTIN_PROFILES.has(name) && !defined.has(name)) add("profile", name, offset, `Cargo profile "${name}" is not dev, release, test or bench and no [profile.${name}] is in the nearest workspace Cargo.toml (cargo refuses it)`, `define [profile.${name}] in the workspace Cargo.toml, or name an existing profile`);
      }
    }
  }
  return out;
}

const packageManifests = (root, files) => files.filter((f) => /(^|\/)package\.json$/.test(f) && scanned(f)).map((file) => ({ file, text: readText(root, file), manifest: readJson(root, file) })).filter((p) => p.manifest?.scripts && typeof p.manifest.scripts === "object");
const scriptLine = (text, name) => lineOf(text, Math.max(0, text.indexOf(JSON.stringify(name))));

// G17: right-release build --skip-checks turns off the gates the release exists to run.
function skipChecks({ root, files }) {
  const out = [];
  for (const { file, text, manifest } of packageManifests(root, files)) {
    for (const [name, command] of Object.entries(manifest.scripts)) {
      if (typeof command === "string" && /\bright-release\b/.test(command) && /(^|\s)--skip-checks(\s|=|$)/.test(command)) out.push({ file, subject: name, problem: `${file}:${scriptLine(text, name)} script "${name}" runs right-release with --skip-checks`, fix: "drop --skip-checks; fix the finding it hides, or record a reviewed exception in the release config" });
    }
  }
  return out;
}

// G18: a debug build without the custom-protocol feature loads the dev server, so `tauri dev` under a qa script tests the dev
// server, not the app that ships. QA runs the built app.
function qaDevServer({ root, files }) {
  const out = [];
  for (const { file, text, manifest } of packageManifests(root, files)) {
    for (const [name, command] of Object.entries(manifest.scripts)) {
      if (/^qa/.test(name) && typeof command === "string" && /\btauri\s+dev\b/.test(command)) out.push({ file, subject: name, problem: `${file}:${scriptLine(text, name)} script "${name}" runs \`tauri dev\`: a debug build without custom-protocol loads the dev server, so QA tests the dev server, not the app`, fix: "run QA against the built app (tauri build --debug with custom-protocol, or the installed app)" });
    }
  }
  return out;
}

// G19: ffmpeg's release gate is the point of crates/rightkit-ffmpeg; allow_in_release_builds and a use of DevFfmpeg::unverified (a call,
// or the path itself, as in .map(DevFfmpeg::unverified)) outside it and its tests open a path that ships a build the gate would have refused. An app pinned to an older rightkit-ffmpeg still
// compiles both, so the names stay refused after the crate stops exporting them. UnverifiedRequest is not named here: it is the
// argument of resolve_ffmpeg_handle(_with), which refuses in release builds, so refusing it would refuse the sanctioned fix.
// DevFfmpeg::try_unverified is the mode-checked constructor and never matches (nor does any other name that merely starts with "unverified").
const DEV_UNVERIFIED = /\bDevFfmpeg\s*::\s*unverified\b/g;
// cfg(feature = "dev-overrides") and cfg(any(test, feature = "dev-overrides")): what they gate is not compiled without the feature.
const DEV_OVERRIDES_PREDICATE = String.raw`(?:feature\s*=\s*"dev-overrides"|any\s*\(\s*(?:test\s*,\s*feature\s*=\s*"dev-overrides"|feature\s*=\s*"dev-overrides"\s*,\s*test)\s*\))`;
const DEV_OVERRIDES_GATE = new RegExp(String.raw`#\s*\[\s*cfg\s*\(\s*${DEV_OVERRIDES_PREDICATE}\s*\)\s*\]`, "g");
// The same gate as an inner attribute that opens the file (only other inner attributes may come before it): the whole file is gated.
const DEV_OVERRIDES_FILE_GATE = new RegExp(String.raw`^(?:\s*#\s*!\s*\[[^\]]*\])*\s*#\s*!\s*\[\s*cfg\s*\(\s*${DEV_OVERRIDES_PREDICATE}\s*\)\s*\]`);
// What starts a gated item or statement (the item rule: ends at its ';' or its closing '}'); anything else is a match arm, a struct field or an expression, which a depth-0 ',' ends too.
const ITEM_START = /^(?:(?:pub|fn|const|static|mod|impl|struct|enum|union|trait|type|use|unsafe|async|extern|let|macro_rules)\b|\{)/;
// A comment or a string or char literal: its text is prose or a message, and its braces are not code.
const NON_CODE = /\/\/[^\n]*|\/\*[\s\S]*?\*\/|b?r(#*)"[\s\S]*?"\1|"(?:\\[\s\S]|[^"\\])*"|'(?:\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|[^\n])|[^\\'\n])'/g;
/** Rust `text` with every comment and string or char literal blanked, offsets and line numbers kept. */
const blankNonCode = (text) => text.replace(NON_CODE, (m) => m.replace(/[^\n]/g, " "));

/** [from, to) spans of `text` that a dev-overrides gate covers (`prose` is its blanked copy, same offsets). The gated item is what
 * follows the attribute, stacked attributes included, up to the first `;` outside brackets or the `}` that closes the first `{`:
 * an fn, mod, impl or block, or a `let` or const that ends at its `;`. A gated match arm or struct field (it starts with no item
 * keyword and no `{`) ends at its `,` outside brackets as well, so an arm with no block never excuses the arms after it.
 * Limits: a gate on `mod x;` covers that line only (x.rs is checked on its own, so a call there is still refused); any other
 * predicate (`all(...)`, `not(...)`, another feature) is no gate; an inner `#![cfg(...)]` is not a span (ffmpegReleaseEscape excuses the whole file for it);
 * a `let` whose value goes on after a block (`if a { b } else { c }`) is covered to that block's end; a gated arm or field
 * whose value has a `,` outside brackets (generics such as `f::<A, B>(...)`) is covered to that comma; a tail whose braces
 * never balance is covered to the end of the file. A hit it misses is refused: gate the call itself. */
function devOverrideItems(text, prose) {
  const spans = [];
  for (const gate of text.matchAll(DEV_OVERRIDES_GATE)) {
    if (prose[gate.index] !== "#") continue; // the attribute is itself inside a comment or a string
    let brackets = 0;
    let braces = 0;
    let end = prose.length;
    let first = gate.index + gate[0].length;
    for (let attribute = /^\s*#\s*\[/.exec(prose.slice(first)); attribute; attribute = /^\s*#\s*\[/.exec(prose.slice(first))) {
      let depth = 1;
      first += attribute[0].length;
      for (; first < prose.length && depth > 0; first++) depth += prose[first] === "[" ? 1 : prose[first] === "]" ? -1 : 0;
    }
    const item = ITEM_START.test(prose.slice(first).trimStart());
    for (let i = gate.index + gate[0].length; i < prose.length; i++) {
      const c = prose[i];
      if (c === "(" || c === "[") brackets += 1;
      else if (c === ")" || c === "]") brackets -= 1;
      else if (c === "{") braces += 1;
      else if (c === "}") braces -= 1;
      if (braces < 0 || brackets < 0) { end = i; break; } // the block or call the attribute sits in closes first
      if (!item && c === "," && brackets === 0 && braces === 0) { end = i + 1; break; } // a match arm or field ends at its comma
      if (brackets === 0 && braces === 0 && (c === ";" || c === "}")) { end = i + 1; break; }
    }
    spans.push([gate.index, end]);
  }
  return spans;
}

function ffmpegReleaseEscape({ root, files }) {
  const out = [];
  for (const file of rustFiles(files)) {
    if (/(^|\/)tests\//.test(file) || /(^|\/)(?:tests|[^/]*_tests?)\.rs$/.test(file) || /(^|\/)crates\/rightkit-ffmpeg\//.test(file)) continue;
    const text = readText(root, file);
    if (!text || !/allow_in_release_builds|DevFfmpeg\s*::\s*unverified/.test(text) || /^\s*#!\[cfg\(test\)\]/m.test(text)) continue;
    const testModule = /^#\[cfg\(test\)\]/m.exec(text)?.index ?? Infinity;
    const prose = blankNonCode(text);
    const gated = devOverrideItems(text, prose);
    const allow = [...blankComments(text).matchAll(/allow_in_release_builds/g)].find((m) => m.index < testModule);
    // Only DevFfmpeg::unverified is excused under a dev-overrides gate: allow_in_release_builds is being removed from the crate
    // and from every app, gated or not.
    // A file that opens with the inner attribute #![cfg(feature = "dev-overrides")] is not compiled without the feature at all.
    const fileGated = DEV_OVERRIDES_FILE_GATE.test(text.replace(/\/\/[^\n]*|\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, " ")));
    const unverified = fileGated ? undefined : [...prose.matchAll(DEV_UNVERIFIED)].find((m) => m.index < testModule && !gated.some(([from, to]) => m.index >= from && m.index < to));
    const uses = [];
    const fixes = [];
    if (allow) { uses.push(`${file}:${lineOf(text, allow.index)} uses allow_in_release_builds`); fixes.push("remove it from non-test code; only tests and crates/rightkit-ffmpeg itself may name it"); }
    if (unverified) { uses.push(`${file}:${lineOf(text, unverified.index)} uses DevFfmpeg::unverified`); fixes.push('resolve the binary with rightkit_ffmpeg::resolve_ffmpeg_handle, which refuses in release builds; keep DevFfmpeg::unverified in tests or under #[cfg(any(test, feature = "dev-overrides"))] (or #![cfg(...)] at the top of the file)'); }
    if (uses.length) out.push({ file, subject: file, problem: `${uses.join(" and ")} outside test code: a release build could ship what the ffmpeg gate refuses`, fix: fixes.join("; ") });
  }
  return out;
}

// G20: the release-switches scan proves a release binary carries no QA or dev switch, from the app's inventory of them. A
// config without one has nothing to prove against.
function switchesInventory({ root, files }) {
  const out = [];
  for (const file of configFiles(files)) {
    const raw = readText(root, file);
    if (raw === null) continue;
    const text = isJsonConfig(file) ? raw : blankComments(raw);
    const dir = dirOf(file);
    let block;
    let named;
    if (isJsonConfig(file)) {
      let config;
      try { config = JSON.parse(raw.replace(/^\uFEFF/, "")); } catch { config = null; }
      const switches = config?.releaseSwitches;
      if (switches && typeof switches === "object") block = { index: jsonKeyOffset(text, "releaseSwitches") };
      if (typeof switches?.inventory === "string") named = switches.inventory;
    } else {
      block = /\breleaseSwitches\s*:\s*\{/.exec(text);
      named = block ? /\binventory\s*:\s*(["'`])([^"'`]+)\1/.exec(braceBlock(text, block.index + block[0].length - 1))?.[2] : undefined;
    }
    const inventory = path.posix.normalize(path.posix.join(dir, named ?? "switches.json"));
    if (fs.existsSync(path.join(root, inventory))) continue;
    out.push({ file, subject: dir, problem: `${file}:${block ? lineOf(text, block.index) : 1} has no switches inventory (${inventory} does not exist)`, fix: named ? `commit ${inventory} or point releaseSwitches.inventory at the app's inventory` : `add ${path.posix.join(dir, "switches.json")} listing the app's QA and dev switches (see packages/release/fixtures/release-switches/app/switches.json)` });
  }
  return out;
}

// G21: Speech.framework must stay out of RightKitSwift entirely (rightkit#978: Apple Speech is removed; Parakeet and Whisper are the
// only engines). swiftc writes the framework into the object file of every module that imports it, so one `import Speech` in any
// RightKitSwift source or test links it into the apps that take that module (HeardRight's App Store policy). The link probe
// (swift/RightKitSwift/LinkProbes/SpeechNoApple, exempt here: its SpeechControl target is the one sanctioned import) is the proof;
// this is the seconds-fast early signal.
const SPEECH_FREE = /^swift\/RightKitSwift\/(?:Sources|Tests)\/.+\.swift$/;
const IMPORT_SPEECH = /^[ \t]*(?:@\w+(?:\([^)]*\))?[ \t]+)*(?:(?:public|internal|package|private|fileprivate|open)[ \t]+)?import[ \t]+(?:(?:struct|class|enum|protocol|typealias|func|var|let)[ \t]+)?Speech\b/m;
function speechLink({ root, files }) {
  const out = [];
  for (const file of files.filter((f) => SPEECH_FREE.test(f))) {
    const text = readText(root, file);
    if (text === null) continue;
    const hit = IMPORT_SPEECH.exec(blankComments(text));
    if (hit) out.push({ file, subject: file, problem: `${file}:${lineOf(text, hit.index)} imports Speech: RightKitSwift must not link Speech.framework (Apple Speech was removed, rightkit#978)`, fix: "delete the import; Parakeet and Whisper are the only speech engines" });
  }
  return out;
}

// G22: the broker compiles; it does not run end-to-end tests. `cargo test`, `cargo run` and `cargo nextest` (plain, through the
// RustRight client as `rustright cargo`, or as `rightkit` while the retired alias lasts) run the test binary or the program inside the
// broker job, which holds the compile slot for the whole run (Pulse, 2026-10-23: 55 minutes with 15 builds queued) and has no GUI
// session or unscrubbed environment a real-app test needs. The fix is `--no-run` to compile and `rightkit-qa run-tests` to run
// outside the broker (crates/rightkit-qa/docs/run-tests.md); for `cargo run`, which has no --no-run, `cargo build --bin` in the broker and the
// built binary outside it (or `rightkit-qa journeys run`); for a whole-workspace run, also leaving the crate out (--exclude).
// Found from files alone, in three steps:
//   1. the end-to-end crates: a Cargo package that depends on rightkit-qa not optionally (the optional dependency is the in-app control
//      server behind a qa-native / dev-control feature) and has a .rs file, outside examples/, that names a driver module of it;
//   2. the commands: `cargo test|run|nextest` in a package.json script, a shell, PowerShell, batch, Node or Python script, a Makefile
//      or justfile recipe, a GitHub workflow `run:` step, a git hook, or a code span of a runbook document;
//   3. the selection: a command that is not `--no-run` or a rightkit-qa run-tests / journeys run, and names an end-to-end crate by
//      -p / --package, --manifest-path, --workspace / --all (a member of the workspace in the working directory), --test or --bin, or by
//      naming nothing in a virtual workspace (`cargo test`, `cargo test --manifest-path Cargo.toml`: every member, or the default-members).
// Known limits, deliberate for an offline check: no cargo binary (a path dependency that cargo adds to a workspace implicitly is not
// a member here), a command assembled from variables is matched on its literal text only, a package.json script that calls another
// script is judged where the cargo text is, a cargo alias (`cargo t`) is not matched, and a bare `cargo test` selects nothing unless the
// directory's manifest is a virtual workspace (a [workspace] with no [package]): there it tests every member, or the default-members.
// A code span of a runbook that is only the command (no argument) is a mention unless it is told to be run (INSTRUCTION_VERB), and a PowerShell
// `<# #>` block is a comment: the same command in a fenced block, a script, a package.json script, a recipe, a workflow or a hook is a command line.
const E2E_DRIVER_MODULES = new Set(["harness", "control", "suite", "scenario", "engine", "in_app", "interactive", "page", "browser", "android"]);
const E2E_GUARD_TARGET = "qa_surface_guard"; // the one test target of an end-to-end crate that only runs the static guard
const E2E_NAME_ONLY = /-e2e$|^qa-/; // a name is not evidence: crates that match only this are listed for a reviewer by e2eCrates()

const unquote = (text) => String(text).replace(/^(["'])(.*)\1$/, "$2");
const escapeRegExp = (text) => String(text).replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
/** A dotted TOML key split at the dots outside quotes: `target.'cfg(unix)'.dependencies` is three parts. */
const tomlPath = (text) => [...String(text).matchAll(/"([^"]*)"|'([^']*)'|([^\s.'"]+)/g)].map((m) => m[1] ?? m[2] ?? m[3]);
const tomlStrings = (text) => [...String(text).matchAll(/"([^"]*)"|'([^']*)'/g)].map((m) => m[1] ?? m[2]);
const uncomment = (line) => line.replace(/^\s*#.*$/, "").replace(/\s+#.*$/, "");

/**
 * What the end-to-end check reads from a Cargo manifest, literal values only: the package name, whether it holds a [workspace] and its
 * members, exclude and default-members (null when it declares none), the dependencies of [dependencies], [dev-dependencies] and their [target.*] tables (inline, dotted-key and
 * `[dependencies.name]` forms, each with optional, package and workspace), [workspace.dependencies] as key -> package, and the
 * [[test]] and [[bin]] tables. Build dependencies are not dependencies of the tests.
 */
function parseCargoManifest(text) {
  const manifest = { name: null, workspace: false, members: [], exclude: [], defaultMembers: null, dependencies: [], workspaceDependencies: new Map(), tests: [], bins: [] };
  const entries = new Map();
  const dependency = (table, key) => {
    const id = `${table}\0${key}`;
    if (!entries.has(id)) { const entry = { key, optional: false, package: undefined, workspace: false }; entries.set(id, entry); manifest.dependencies.push(entry); }
    return entries.get(id);
  };
  const setAttribute = (entry, attribute, value) => {
    if (attribute === "optional") entry.optional = entry.optional || value === "true";
    else if (attribute === "package") entry.package = tomlStrings(value)[0] ?? entry.package;
    else if (attribute === "workspace") entry.workspace = entry.workspace || value === "true";
  };
  const setInline = (entry, value) => {
    if (/\boptional\s*=\s*true\b/.test(value)) entry.optional = true;
    const renamed = /\bpackage\s*=\s*(?:"([^"]+)"|'([^']+)')/.exec(value);
    if (renamed) entry.package = renamed[1] ?? renamed[2];
    if (/\bworkspace\s*=\s*true\b/.test(value)) entry.workspace = true;
  };
  const lines = String(text ?? "").split("\n");
  let section = { kind: "other" };
  for (let i = 0; i < lines.length; i++) {
    const line = uncomment(lines[i]);
    const header = /^\s*(\[\[?)\s*(.+?)\s*\]\]?\s*$/.exec(line);
    if (header) {
      const parts = tomlPath(header[2]);
      if (header[1] === "[[") {
        const item = parts[0] === "test" || parts[0] === "bin" ? { name: undefined, path: undefined } : null;
        if (item) manifest[parts[0] === "test" ? "tests" : "bins"].push(item);
        section = item ? { kind: "target", item } : { kind: "other" };
        continue;
      }
      const at = parts[0] === "dependencies" || parts[0] === "dev-dependencies" ? 0 : parts[0] === "target" && (parts[2] === "dependencies" || parts[2] === "dev-dependencies") ? 2 : -1;
      if (parts[0] === "package" && parts.length === 1) section = { kind: "package" };
      else if (parts[0] === "workspace") {
        manifest.workspace = true;
        section = parts.length === 1 ? { kind: "workspace" } : parts[1] === "dependencies" ? (parts.length === 2 ? { kind: "workspace-dependencies" } : { kind: "workspace-dependency", key: parts[2] }) : { kind: "other" };
      } else if (at >= 0) section = parts.length === at + 1 ? { kind: "dependencies", table: parts.join(".") } : { kind: "dependency", table: parts.slice(0, at + 1).join("."), key: parts[at + 1] };
      else section = { kind: "other" };
      continue;
    }
    const kv = /^\s*("[^"]+"|'[^']+'|[A-Za-z0-9_-]+)(?:\s*\.\s*("[^"]+"|'[^']+'|[A-Za-z0-9_-]+))?\s*=\s*(.*?)\s*$/.exec(line);
    if (!kv) continue;
    const key = unquote(kv[1]);
    const attribute = kv[2] === undefined ? undefined : unquote(kv[2]);
    const value = kv[3];
    switch (section.kind) {
      case "package":
        if (key === "name" && attribute === undefined) manifest.name = tomlStrings(value)[0] ?? null;
        break;
      case "workspace":
        if ((key === "members" || key === "exclude" || key === "default-members") && attribute === undefined) {
          let list = value;
          if (list.startsWith("[")) while (!list.includes("]") && i + 1 < lines.length) list += ` ${uncomment(lines[++i])}`;
          if (key === "default-members") manifest.defaultMembers = [...(manifest.defaultMembers ?? []), ...tomlStrings(list)];
          else manifest[key].push(...tomlStrings(list));
        }
        break;
      case "target":
        if ((key === "name" || key === "path") && attribute === undefined) section.item[key] = tomlStrings(value)[0];
        break;
      case "dependencies":
        if (attribute === undefined) setInline(dependency(section.table, key), value); else setAttribute(dependency(section.table, key), attribute, value);
        break;
      case "dependency":
        if (attribute === undefined) setAttribute(dependency(section.table, section.key), key, value);
        break;
      case "workspace-dependencies":
        if (attribute === undefined) manifest.workspaceDependencies.set(key, /\bpackage\s*=\s*(?:"([^"]+)"|'([^']+)')/.exec(value)?.slice(1).find(Boolean) ?? key);
        else if (attribute === "package") manifest.workspaceDependencies.set(key, tomlStrings(value)[0] ?? key);
        break;
      case "workspace-dependency":
        if (key === "package" && attribute === undefined) manifest.workspaceDependencies.set(section.key, tomlStrings(value)[0] ?? section.key);
        else if (!manifest.workspaceDependencies.has(section.key)) manifest.workspaceDependencies.set(section.key, section.key);
        break;
      default:
    }
  }
  return manifest;
}

/** A `[workspace] members` pattern (`crates/*`, `apps/**`, `./x`) as a regular expression over a posix path; a pattern that is no
 * valid glob matches nothing (the rule must not throw on a manifest cargo would refuse). */
function memberPattern(glob) {
  const source = String(glob).replace(/^\.\//, "").replace(/\/+$/, "").split("**").map((part) => part.replace(/[.+^$(){}|\\]/g, "\\$&").replace(/\*/g, "[^/]*").replace(/\?/g, "[^/]")).join(".*");
  try { return new RegExp(`^${source}$`); } catch { return /$^/; }
}

/** True when the Rust source names a driver module of rightkit-qa through any of `names` (its crate identifier(s) in this package):
 * `rightkit_qa::harness`, or a `use rightkit_qa::{...}` list with a driver module among its top-level items. Comments do not count. */
function namesDriverModule(source, names) {
  const text = source.replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, " ")).replace(/\/\/[^\n]*/g, "");
  for (const name of names) {
    for (const m of text.matchAll(new RegExp(`(?<!\\w)${escapeRegExp(name)}\\s*::\\s*(\\{|[A-Za-z_]\\w*)`, "g"))) {
      if (m[1] !== "{") { if (E2E_DRIVER_MODULES.has(m[1])) return true; continue; }
      const list = braceBlock(text, m.index + m[0].length - 1).slice(1, -1);
      let depth = 0, item = "";
      const items = [];
      for (const ch of list) {
        if (ch === "{") depth += 1; else if (ch === "}") depth -= 1;
        if (ch === "," && depth === 0) { items.push(item); item = ""; } else item += ch;
      }
      items.push(item);
      if (items.some((it) => E2E_DRIVER_MODULES.has(/^\s*([A-Za-z_]\w*)/.exec(it)?.[1]))) return true;
    }
  }
  return false;
}

/**
 * The Cargo layout of a tree and the end-to-end crates in it. `crates` are the end-to-end ones as { name, dir, tests, bins } (a
 * package that depends on rightkit-qa not optionally and has a non-example .rs file naming one of its driver modules); `nameOnly`
 * lists packages named like one (`*-e2e`, `qa-*`) that are not, for a reviewer: a name is not evidence.
 */
export function e2eCrates(root, files) {
  const manifests = new Map();
  for (const file of files.filter((f) => /(^|\/)Cargo\.toml$/.test(f) && scanned(f))) {
    const text = readText(root, file);
    if (text !== null) manifests.set(dirOf(file), parseCargoManifest(text));
  }
  /** The package directory a file belongs to: the nearest directory above it with a Cargo.toml, when that holds a [package]. */
  const ownerOf = (file) => {
    for (let dir = dirOf(file); ; dir = dirOf(dir)) {
      const manifest = manifests.get(dir);
      if (manifest) return manifest.name === null ? null : dir;
      if (dir === ".") return null;
    }
  };
  const packageOf = (dep, dir) => {
    if (dep.package) return dep.package;
    if (dep.workspace) {
      for (let d = dir; ; d = dirOf(d)) {
        const inherited = manifests.get(d)?.workspaceDependencies.get(dep.key);
        if (inherited) return inherited;
        if (d === ".") break;
      }
    }
    return dep.key;
  };
  const identifiers = new Map(); // package dir -> how Rust code names rightkit-qa there (the key, with - as _)
  for (const [dir, manifest] of manifests) {
    if (manifest.name === null) continue;
    const names = manifest.dependencies.filter((dep) => !dep.optional && packageOf(dep, dir) === "rightkit-qa").map((dep) => dep.key.replaceAll("-", "_"));
    if (names.length) identifiers.set(dir, [...new Set(names)]);
  }
  const driving = new Set();
  if (identifiers.size) {
    for (const file of rustFiles(files)) {
      const dir = ownerOf(file);
      if (dir === null || !identifiers.has(dir) || driving.has(dir) || (dir === "." ? file : file.slice(dir.length + 1)).startsWith("examples/")) continue;
      const text = readText(root, file);
      if (text !== null && identifiers.get(dir).some((name) => text.includes(name)) && namesDriverModule(text, identifiers.get(dir))) driving.add(dir);
    }
  }
  const crates = [...driving].sort().map((dir) => {
    const manifest = manifests.get(dir);
    const within = (file) => (dir === "." ? file : file.startsWith(`${dir}/`) ? file.slice(dir.length + 1) : null);
    const tests = new Set(manifest.tests.map((t) => t.name).filter(Boolean));
    const bins = new Set(manifest.bins.map((b) => b.name).filter(Boolean));
    for (const file of files) {
      const rel = within(file);
      if (rel === null || !scanned(file) || ownerOf(file) !== dir) continue;
      const test = /^tests\/([^/]+)(?:\.rs|\/main\.rs)$/.exec(rel);
      if (test) tests.add(test[1]);
      const bin = /^src\/bin\/([^/]+)(?:\.rs|\/main\.rs)$/.exec(rel);
      if (bin) bins.add(bin[1]);
      if (rel === "src/main.rs") bins.add(manifest.name);
    }
    return { name: manifest.name, dir, tests, bins };
  });
  const nameOnly = [...manifests].filter(([dir, m]) => m.name !== null && E2E_NAME_ONLY.test(m.name) && !driving.has(dir)).map(([, m]) => m.name).sort();
  /** The end-to-end crates that are members of the workspace rooted at `wsDir`: its root package, and every crate that matches a
   * `members` glob (or, with `defaultOnly`, the `default-members` list when there is one), is not under `exclude` and is not a workspace root
   * itself (a nested [workspace] makes a crate its own root). */
  const membersOf = (wsDir, { defaultOnly = false } = {}) => {
    const ws = manifests.get(wsDir);
    if (!ws?.workspace) return [];
    // `defaultOnly`: what a bare `cargo test` in a virtual workspace selects, its default-members when it declares them, else every member.
    const included = (defaultOnly && ws.defaultMembers !== null ? ws.defaultMembers : ws.members).map(memberPattern);
    const excluded = ws.exclude.map((x) => String(x).replace(/^\.\//, "").replace(/\/+$/, ""));
    return crates.filter((c) => {
      if (c.dir === wsDir) return true;
      const rel = wsDir === "." ? c.dir : c.dir.startsWith(`${wsDir}/`) ? c.dir.slice(wsDir.length + 1) : null;
      return rel !== null && !manifests.get(c.dir).workspace && included.some((re) => re.test(rel)) && !excluded.some((x) => rel === x || rel.startsWith(`${x}/`));
    });
  };
  return { crates, nameOnly, manifests, membersOf };
}

const CARGO_COMMAND = /(?<![\w-])((?:(?:rustright|rightkit)\s+)?cargo)\s+(?:\+\S+\s+)?(test|run|nextest)\b([^&;|`\n]*)/g;
const CD_COMMAND = /(?<![\w./-])(?:cd|Set-Location)\s+(?:-(?:Path|LiteralPath)\s+)?("[^"]*"|'[^']*'|[^\s;&|)]+)/gi;
const COMMENT_LINE = /^\s*(?:#|\/\/|\/?\*|;|::|REM\b)/i;
const QA_RUNNER = /\brightkit-qa(?:\.exe)?\s+(?:run-tests|journeys\s+run)\b/;
const NEXTEST_NO_TESTS = new Set("list archive show-config self help".split(" ")); // nextest subcommands that run no test
const HISTORY_DOC = /^docs\/(?:archive|plans|provenance|handoff[^/]*)\/|(?:^|\/)(?:tasks|evidence)\/|(?:^|\/)(?:changelog|pending|status|state)\.md$/i;
const HOOK_FILE = /(?:^|\/)(?:\.githooks|\.husky|githooks)\/(?!_\/)[^/]+/;
const WORKFLOW_FILE = /^\.github\/(?:workflows\/[^/]+|actions\/.+\/action)\.ya?ml$/;
const BUILD_FILE = /(?:^|\/)(?:Makefile|makefile|GNUmakefile|[Jj]ustfile|\.justfile)$|\.mk$/;
const SCRIPT_FILE = /\.(?:sh|bash|zsh|ps1|psm1|bat|cmd|mjs|cjs|js|py)$/i;
// A code span in running text that is only the cargo command (`cargo test`, `rustright cargo test`: no argument) names the command as often as it
// tells a reader to run it ("`cargo test` unit tests: ...", "`cargo test` would hold the compile slot", "only CI runs `cargo test`", a list item
// "`cargo test`: Rust unit tests"). It is a command line only where an imperative verb stands right before it in its clause and nothing in that
// clause negates it: "Run `cargo test` before you push", not "Do not run `cargo test`". With an argument, in a fenced block, a script, a package.json
// script, a recipe, a workflow step or a hook, the same words are a command line whatever stands around them.
const INSTRUCTION_VERB = /\b(?:run|use|execute|invoke|call|type)[*_]*\s*$/i;
const NEGATION = /\b(?:not|never|no longer|avoid|without|instead of|rather than)\b|n't\b/i;
const instructsToRun = (before) => {
  const clause = String(before ?? "").split(/[.;!?]\s+|:\s+/).pop();
  return INSTRUCTION_VERB.test(clause) && !NEGATION.test(clause);
};

/** The physical lines ({ no, text }) of a PowerShell script with its `<# ... #>` block comments blanked, line numbers kept. A block opens only
 * where `<#` is the first thing on a line, so a `<#` met after code (in a string, say) never hides what follows it; code after the `#>` that
 * closes a block on the same line is kept. */
function withoutPowerShellBlockComments(lines) {
  let inBlock = false;
  return lines.map(({ no, text }) => {
    let rest = text;
    for (;;) {
      if (!inBlock) {
        const open = /^\s*<#/.exec(rest);
        if (!open) break;
        inBlock = true;
        rest = rest.slice(open[0].length);
      }
      const end = rest.indexOf("#>");
      if (end < 0) { rest = ""; break; }
      inBlock = false;
      rest = rest.slice(end + 2);
    }
    return { no, text: rest };
  });
}

/** A script's `cd` / `Set-Location` target applied to `cwd` (a posix path from the repository root). A target that is not a plain
 * relative path (a variable, a substitution, an absolute path, one that leaves the repository) leaves the directory as it was: the
 * `cd "$(dirname "$0")/.."` of a script under scripts/ is the repository root, where a script starts. */
function changeDirectory(cwd, target) {
  const t = unquote(target);
  if (!t || /[$`(%~]/.test(t) || /^([\\/]|[A-Za-z]:)/.test(t) || t === "-") return cwd;
  const next = path.posix.normalize(path.posix.join(cwd, t.replaceAll("\\", "/")));
  return next === ".." || next.startsWith("../") ? cwd : next;
}

/** The logical lines of physical `lines` ({ no, text }): comment lines dropped, and a line that ends with `continuation` joined to the
 * next, numbered by the line the command starts on. */
function logicalLines(lines, continuation) {
  const out = [];
  let pending = null;
  for (const line of lines) {
    if (!pending && COMMENT_LINE.test(line.text)) continue;
    const text = line.text.replace(/\s+$/, "");
    const joined = pending ? `${pending.text} ${text.trim()}` : text;
    const no = pending?.no ?? line.no;
    if (continuation && text.endsWith(continuation)) { pending = { no, text: joined.slice(0, -continuation.length) }; continue; }
    pending = null;
    out.push({ no, text: joined });
  }
  if (pending) out.push(pending);
  return out;
}

/** The `run:` steps of a GitHub workflow or composite action: { lines, cwd } where cwd is the step's working-directory (the
 * repository root when it has none, or one that is an expression). */
function workflowSteps(text) {
  const lines = text.split("\n");
  const indent = (l) => l.length - l.trimStart().length;
  const steps = [];
  lines.forEach((raw, i) => {
    const m = /^(\s*)(-\s+)?run:\s*(.*?)\s*$/.exec(raw);
    if (!m) return;
    const keyColumn = m[1].length + (m[2]?.length ?? 0);
    const value = m[3];
    let block;
    if (/^[|>][+-]?\d*(?:\s+#.*)?$/.test(value)) {
      block = [];
      for (let j = i + 1; j < lines.length; j++) {
        if (lines[j].trim() === "") continue;
        if (indent(lines[j]) <= keyColumn) break;
        block.push({ no: j + 1, text: lines[j].trim() });
      }
      // A folded scalar (`>`) is one line to the shell.
      if (value.startsWith(">") && block.length) block = [{ no: block[0].no, text: block.map((l) => l.text).join(" ") }];
    } else {
      const plain = /^(["'])(.*)\1$/.test(value) ? unquote(value) : value.replace(/\s+#.*$/, "");
      block = plain ? [{ no: i + 1, text: plain }] : [];
    }
    // The step's own working-directory sits beside `run:` (same column), on either side of it.
    const sibling = (j) => { const k = /^(\s*)(-\s+)?working-directory:\s*(.*?)\s*$/.exec(lines[j]); return k && k[1].length + (k[2]?.length ?? 0) === keyColumn ? unquote(k[3].replace(/\s+#.*$/, "")) : null; };
    let directory = null;
    for (let j = i - 1; j >= 0 && directory === null; j--) {
      if (lines[j].trim() === "") continue;
      directory = sibling(j);
      if (indent(lines[j]) < keyColumn) break;
    }
    for (let j = i + 1; j < lines.length && directory === null; j++) {
      if (lines[j].trim() === "") continue;
      if (indent(lines[j]) < keyColumn) break;
      directory = sibling(j);
    }
    steps.push({ lines: block, cwd: directory === null ? "." : changeDirectory(".", directory) });
  });
  return steps;
}

/** The command-bearing units of a runbook document: each fenced code block ({ lines }) and each inline code span ({ lines: one line, inline, before: the
 * text before it on its line }). Prose outside code is never a command. */
function markdownUnits(text) {
  const units = [];
  let fence = null;
  text.split("\n").forEach((raw, i) => {
    if (fence) {
      const close = /^\s*(`{3,}|~{3,})\s*$/.exec(raw);
      if (close && close[1][0] === fence.char && close[1].length >= fence.length) { units.push({ lines: fence.lines }); fence = null; } else fence.lines.push({ no: i + 1, text: raw });
      return;
    }
    const open = /^\s*(`{3,}|~{3,})/.exec(raw);
    if (open) { fence = { char: open[1][0], length: open[1].length, lines: [] }; return; }
    for (const span of raw.matchAll(/(`+)(.+?)\1(?!`)/g)) units.push({ lines: [{ no: i + 1, text: span[2].trim() }], inline: true, before: raw.slice(0, span.index) });
  });
  if (fence) units.push({ lines: fence.lines });
  return units;
}

// G22: see the block comment above.
function e2eUnderCargoTest({ root, files }) {
  const layout = e2eCrates(root, files);
  if (!layout.crates.length) return [];
  const out = [];
  const seen = new Set();
  const flagValues = (tokens, ...names) => tokens.flatMap((t, i) => names.flatMap((name) => (t === name ? (i + 1 < tokens.length ? [tokens[i + 1]] : []) : name.startsWith("--") && t.startsWith(`${name}=`) ? [t.slice(name.length + 1)] : [])));
  /** The directory of the manifest a --manifest-path names (relative to the cwd, then to the repository root), when it holds one. */
  const manifestDirectory = (value, cwd) => {
    const base = value.replaceAll("\\", "/").replace(/(^|\/)Cargo\.toml$/, "") || ".";
    if (path.posix.isAbsolute(base) || /^[A-Za-z]:/.test(base)) return null;
    for (const from of [cwd, "."]) {
      const dir = path.posix.normalize(path.posix.join(from, base));
      if (dir !== ".." && !dir.startsWith("../") && layout.manifests.has(dir)) return dir;
    }
    return null;
  };
  /** The nearest directory at or above `cwd` that holds a Cargo.toml, as cargo finds the manifest with no --manifest-path; null when none. */
  const nearestManifestDirectory = (cwd) => {
    for (let dir = cwd; ; dir = dirOf(dir)) {
      if (layout.manifests.has(dir)) return dir;
      if (dir === "." || dir === "") return null;
    }
  };
  /**
   * The end-to-end crates a cargo command selects, each with the flag that did it: [{ crate, selector, wide, manifestPath }], first rule first.
   * `wide` marks a selection of a whole workspace (--workspace / --all, or a bare test run in a virtual workspace), whose fix is to leave the crate
   * out of the run; `manifestPath` is the --manifest-path the selection went through, if any.
   */
  const selected = (tokens, verb, cwd) => {
    const isRun = verb === "run";
    const picks = new Map();
    const pick = (crate, selector, how = {}) => { if (!picks.has(crate)) picks.set(crate, { selector, ...how }); };
    const packages = flagValues(tokens, "--package", "-p");
    const manifestPaths = flagValues(tokens, "--manifest-path");
    const tests = flagValues(tokens, "--test");
    const wholeWorkspace = tokens.includes("--workspace") || tokens.includes("--all");
    const excluded = new Set(flagValues(tokens, "--exclude"));
    const guardOnly = tests.length > 0 && tests.every((t) => t === E2E_GUARD_TARGET); // `--test qa_surface_guard` runs the static guard only
    const members = (dir, defaultOnly = false) => layout.membersOf(dir, { defaultOnly }).filter((c) => !excluded.has(c.name));
    if (!guardOnly) {
      for (const p of packages) for (const c of layout.crates.filter((crate) => crate.name === p)) pick(c, `-p ${p}`);
      for (const mp of manifestPaths) {
        const dir = manifestDirectory(mp, cwd);
        if (dir === null) continue;
        for (const c of layout.crates.filter((crate) => crate.dir === dir)) pick(c, `--manifest-path ${mp}`, { manifestPath: mp });
        if (wholeWorkspace) for (const c of members(dir)) pick(c, `--manifest-path ${mp} ${tokens.includes("--workspace") ? "--workspace" : "--all"}`, { wide: true, manifestPath: mp });
      }
      if (wholeWorkspace && !manifestPaths.length) for (const c of members(cwd)) pick(c, tokens.includes("--workspace") ? "--workspace" : "--all", { wide: true });
      // No -p, no --workspace, no named target: in a virtual workspace (a [workspace] with no [package]) cargo tests every member, or the
      // default-members when it declares them. GenRight's `rustright cargo test --manifest-path Cargo.toml`, its root a virtual workspace that holds
      // genright-e2e, names no crate and no flag, and runs the end-to-end crate in the broker all the same. A root with a package of its own tests
      // that package only, so it selects nothing here (the limit below). `cargo run` needs a target, which --bin/-p already select.
      const targeted = tests.length > 0 || flagValues(tokens, "--bin", "--example", "--bench").length > 0;
      if (!isRun && !packages.length && !wholeWorkspace && !targeted) {
        for (const [dir, mp] of manifestPaths.length ? manifestPaths.map((m) => [manifestDirectory(m, cwd), m]) : [[nearestManifestDirectory(cwd), null]]) {
          const manifest = dir === null ? undefined : layout.manifests.get(dir);
          if (!manifest?.workspace || manifest.name !== null) continue;
          for (const c of members(dir, true)) pick(c, mp === null ? "" : `--manifest-path ${mp}`, { wide: true, ...(mp === null ? {} : { manifestPath: mp }) });
        }
      }
    }
    if (!packages.length && !manifestPaths.length) {
      for (const t of tests) {
        const owners = t === E2E_GUARD_TARGET ? [] : layout.crates.filter((c) => c.tests.has(t));
        if (owners.length === 1) pick(owners[0], `--test ${t}`);
      }
    }
    if (isRun) for (const b of flagValues(tokens, "--bin")) for (const c of layout.crates.filter((crate) => crate.bins.has(b))) pick(c, `--bin ${b}`);
    return [...picks].map(([crate, how]) => ({ crate, ...how }));
  };
  /**
   * What to do about a finding. The test binary of `cargo test` / `nextest` is compiled with --no-run and run by rightkit-qa outside the broker; a
   * workspace-wide run must also leave the crate out (a --no-run on the whole workspace compiles it all and tests none). `cargo run` has no --no-run:
   * the program is built in the broker and the built binary runs outside it.
   */
  const fixFor = (crate, verb, tokens, { wide, manifestPath }) => {
    if (verb === "run") {
      const named = flagValues(tokens, "--bin").find((b) => crate.bins.has(b));
      const bin = named ?? (crate.bins.size === 1 ? [...crate.bins][0] : "<bin>");
      return `build it in the broker (rustright cargo build${manifestPath === undefined ? "" : ` --manifest-path ${manifestPath}`} -p ${crate.name} --bin ${bin}) and run the built binary outside the broker (or rightkit-qa journeys run)`;
    }
    const runner = `rightkit-qa run-tests -p ${crate.name} [--test <target>] -- <libtest args>`;
    return wide
      ? `leave it out of the workspace run (--workspace --exclude ${crate.name}), compile it with --no-run and run it outside the broker: ${runner}`
      : `compile it with --no-run and run it outside the broker: ${runner}`;
  };
  /** Scan logical lines ({ no, text }) that run in order from `cwd`; `what` names the place and `subject` overrides the crate name in the identity. */
  const scan = (file, lines, cwd, what, subject, span = null) => {
    for (const { no, text } of lines) {
      if (!/cargo|\bcd\b|Set-Location/i.test(text)) continue; // a line with neither a command nor a directory change cannot matter
      const events = [...text.matchAll(CD_COMMAND)].map((m) => ({ at: m.index, cd: m[1] })).concat([...text.matchAll(CARGO_COMMAND)].map((m) => ({ at: m.index, m })));
      for (const event of events.sort((a, b) => a.at - b.at)) {
        if (event.cd !== undefined) { cwd = changeDirectory(cwd, event.cd); continue; }
        const [, client, verb] = event.m;
        // A command inside a string literal ends at the quote that closes it: `run("rustright cargo test -p x")`.
        let rest = event.m[3];
        for (const quote of ['"', "'"]) {
          if ((rest.split(quote).length - 1) % 2 === 1 && (text.slice(0, event.at).split(quote).length - 1) % 2 === 1) rest = rest.slice(0, rest.indexOf(quote));
        }
        const tokens = (rest.match(/(?:[^\s"']+|"[^"]*"|'[^']*')+/g) ?? []).map((t) => t.replace(/["']/g, "").replace(/\)+$/, ""));
        const ownArguments = tokens.indexOf("--") < 0 ? tokens : tokens.slice(0, tokens.indexOf("--"));
        const segment = text.slice(Math.max(text.lastIndexOf("&", event.at), text.lastIndexOf(";", event.at), text.lastIndexOf("|", event.at), text.lastIndexOf("`", event.at)) + 1, event.at + event.m[0].length);
        // A code span in running text that is only the command is a mention unless it is told to be run (INSTRUCTION_VERB).
        if (span && tokens.length === 0 && text.trim() === event.m[0].trim() && !instructsToRun(span.before)) continue;
        if (ownArguments.includes("--no-run") || QA_RUNNER.test(segment)) continue;
        if (ownArguments.some((t) => t === "--help" || t === "-h" || t === "--version" || t === "-V")) continue;
        if (verb === "nextest" && NEXTEST_NO_TESTS.has(tokens[0])) continue;
        for (const { crate, selector, wide, manifestPath } of selected(ownArguments, verb, cwd)) {
          const key = `${file}\0${no}\0${crate.name}`;
          if (seen.has(key)) continue;
          seen.add(key);
          const via = [client.replace(/\s+/g, " "), verb, selector].filter(Boolean).join(" ");
          out.push({ file, subject: subject ?? crate.name, problem: `${file}:${no} ${what} runs the end-to-end crate ${crate.name} under cargo test (${via}): the test binary runs in the broker's context and holds its compile slot for the whole run`, fix: fixFor(crate, verb, ownArguments, { wide, manifestPath }) });
        }
      }
    }
  };
  for (const { file, text, manifest } of packageManifests(root, files)) {
    for (const [name, command] of Object.entries(manifest.scripts)) {
      if (typeof command === "string") scan(file, [{ no: scriptLine(text, name), text: command }], dirOf(file), `script "${name}"`, name);
    }
  }
  for (const file of files.filter(scanned)) {
    const base = path.posix.basename(file);
    const runbook = (file === "README.md" || file === "AGENTS.md" || file === "CLAUDE.md" || /^docs\/.+\.md$/.test(file)) && !HISTORY_DOC.test(file) && !/\d{4}-\d{2}-\d{2}/.test(base);
    const workflow = WORKFLOW_FILE.test(file);
    const hook = !workflow && HOOK_FILE.test(file);
    const recipe = !workflow && !hook && BUILD_FILE.test(file);
    const script = !workflow && !hook && !recipe && SCRIPT_FILE.test(file);
    if (!(runbook || workflow || hook || recipe || script) || base === "package.json") continue;
    const content = readText(root, file);
    if (content === null || !/cargo/.test(content)) continue;
    const continuation = /\.(?:ps1|psm1)$/i.test(file) ? "`" : /\.(?:bat|cmd)$/i.test(file) ? "^" : "\\";
    const physical = content.split("\n").map((line, i) => ({ no: i + 1, text: line }));
    if (workflow) for (const step of workflowSteps(content)) scan(file, logicalLines(step.lines, continuation), step.cwd, "workflow step");
    else if (runbook) for (const unit of markdownUnits(content)) scan(file, logicalLines(unit.lines, continuation), ".", "runbook command", undefined, unit.inline ? unit : null);
    else scan(file, logicalLines(/\.(?:ps1|psm1)$/i.test(file) ? withoutPowerShellBlockComments(physical) : physical, continuation), ".", hook ? "git hook" : recipe ? "recipe" : "command");
  }
  return out;
}

// G28 (rightkit#1268, GATE-CONTRACT [GC-T19]): every pushed commit cites its issue and, for a code or behaviour change, its contract section.
// Adrian, 2026-10-29: "No changes happen without a contract and issues on GitHub." The commits judged are the ones this push adds: those in
// RK_PUSH_BEFORE..<commit> when CI names the push's previous tip (the plan job's preflight does), else those between the merge-base with
// origin/main and <commit> (what a local run is about to push). A commit already on origin/main, a tree (--worktree), or a repository with no
// origin/main and no named push range has nothing pending, so nothing is judged. The message must cite an issue (`#N`, `owner/repo#N` or a
// GitHub issue URL); with RK_VERIFY_ISSUES=1 and a readable `gh`, each cited issue must exist. A commit that changes code or behaviour (any
// non-documentation file) must also carry a `Contract: <file>#<section>` line naming a file of that commit whose text holds the section
// (a bracketed clause id such as GC-A07, or a heading). The finding has no identity: a baseline cannot excuse a missing citation.
const CITES_ISSUE = /#\d+\b|github\.com\/[\w.-]+\/[\w.-]+\/issues\/\d+/;
const CONTRACT_LINE = /^Contract:[ \t]*(\S+?)#(\S.*?)[ \t]*$/m;
/** `#N`, `repo#N` or `owner/repo#N` in a message (the Contract line's `file#section` is not read: its section is not a number). */
const ISSUE_REFS = /((?:[\w.-]+\/)?[\w.-]*)#(\d+)\b/g;
/** Files whose change is documentation, a lock or a data record, never code or behaviour: a commit of only these needs no contract line. */
const NOT_CODE = /(?:\.(?:md|mdx|txt|lock|svg|png|jpe?g|gif|ico|webp|pdf)$|(?:^|\/)(?:docs|\.github\/ISSUE_TEMPLATE)\/|(?:^|\/)(?:CHANGELOG|README|LICENSE[^/]*|NOTICE|CODEOWNERS|INDEX)(?:\.[a-z]+)?$|(?:^|\/)(?:pnpm-lock\.yaml|package-lock\.json|Cargo\.lock|Package\.resolved)$)/i;

/** The non-merge commits this push adds (oldest first), or [] when none are pending or there is no anchor. */
function pendingCommits(repo, commit, env = process.env) {
  try {
    if (gitLookup(["cat-file", "-t", commit], { cwd: repo }).trim() !== "commit") return [];
    const named = String(env.RK_PUSH_BEFORE ?? "").trim();
    let base = null;
    if (/^[0-9a-f]{40,64}$/.test(named) && !/^0+$/.test(named)) { try { git(["cat-file", "-e", `${named}^{commit}`], { cwd: repo }); base = named; } catch { base = null; } }
    base ??= gitLookup(["merge-base", commit, "origin/main"], { cwd: repo }).trim();
    if (!base) return [];
    return git(["rev-list", "--no-merges", "--reverse", `${base}..${commit}`], { cwd: repo }).split("\n").filter(Boolean);
  } catch { return []; }
}

/** The `gh` reading of one cited issue: null when it exists, else why not. Only asked when RK_VERIFY_ISSUES=1. */
function issueMissing(ref, repoFallback, env) {
  // `owner/repo#N` names its repository; `repo#N` borrows the owner of GITHUB_REPOSITORY; `#N` is that repository.
  const owner = String(repoFallback ?? "").split("/")[0];
  const slug = ref.repo.includes("/") ? ref.repo : ref.repo && owner ? `${owner}/${ref.repo}` : ref.repo ? "" : String(repoFallback ?? "");
  if (!slug) return `${ref.repo}#${ref.number}: no repository to look it up in (set GITHUB_REPOSITORY)`;
  const r = spawnSync("gh", ["api", `repos/${slug}/issues/${ref.number}`, "--jq", ".number"], { encoding: "utf8", env: gitEnv(env.GH_TOKEN ? { GH_TOKEN: env.GH_TOKEN } : {}), timeout: 30_000 });
  return !r.error && r.status === 0 && String(r.stdout).trim() === String(ref.number) ? null : `${slug}#${ref.number} could not be read on GitHub (it must exist)`;
}

function commitCitations({ repo, commit, env = process.env }) {
  const out = [];
  const verify = env.RK_VERIFY_ISSUES === "1";
  for (const sha of pendingCommits(repo, commit, env)) {
    const message = git(["log", "-1", "--format=%B", sha], { cwd: repo });
    const subject = message.split("\n", 1)[0].slice(0, 90);
    const add = (problem, fix) => out.push({ problem: `commit ${sha.slice(0, 12)} (${subject}) ${problem}`, fix });
    const issues = [...message.matchAll(ISSUE_REFS)].map((m) => ({ repo: m[1], number: m[2] }));
    if (!CITES_ISSUE.test(message)) { add("cites no issue", "add the issue it serves to the message: `#N` (this repository) or `owner/repo#N`; file the issue first if none exists"); continue; }
    if (verify) for (const ref of issues) { const why = issueMissing(ref, env.GITHUB_REPOSITORY, env); if (why) add(`cites an issue that does not resolve: ${why}`, "cite an existing issue of the owning repository"); }
    const files = git(["diff-tree", "-r", "--root", "--no-commit-id", "--name-only", "-z", sha], { cwd: repo }).split("\0").filter(Boolean);
    if (!files.some((f) => !NOT_CODE.test(f))) continue;
    const cite = CONTRACT_LINE.exec(message);
    if (!cite) { add("changes code or behaviour but has no `Contract: <file>#<section>` line", "add a line `Contract: docs/<CONTRACT>.md#<clause id or heading>` naming the contract section the change serves"); continue; }
    let text = null;
    try { text = git(["cat-file", "-p", `${sha}:${cite[1]}`], { cwd: repo }); } catch { text = null; }
    const section = cite[2];
    const slug = (h) => h.toLowerCase().replace(/[^\p{L}\p{N}\s_-]/gu, "").trim().replace(/\s+/g, "-");
    const found = text !== null && (text.includes(`[${section}]`) || text.split("\n").some((l) => /^#{1,6}\s/.test(l) && (slug(l.replace(/^#{1,6}\s+/, "")) === section.toLowerCase() || l.replace(/^#{1,6}\s+/, "").trim() === section)));
    if (text === null) add(`cites the contract file ${cite[1]}, which that commit does not hold`, "name a contract file of the repository");
    else if (!found) add(`cites ${cite[1]}#${section}, but that file has no clause [${section}] or heading of that name`, "name an existing clause id (as written in brackets, e.g. GC-A07) or heading of the contract file");
  }
  return out;
}

// G23 (rightkit#1221): no scratch checkout. Adrian's standing rule: no worktree, clone or branch for a build; the primary checkout, warm cache,
// one build per host. The release canary cloned every app twice per run and ran cold, and nobody caught it because the rule was prose. A script
// under scripts/ (any directory of that name, so an app's too), packages/release/ or ci/ must not invoke `git clone`, `git worktree add`, a
// checkout into a path outside the repository (`checkout-index --prefix=<dir>`, `--work-tree=<dir> checkout`), or `git archive` in a file that
// also runs a build, test, install, check, clippy, run or pack command (the extracted tree is built). A file may be named in the repository's own
// ci/gate.config.json `scratchCheckoutAllowlist`: [{ "file", "issue", "reason" }], each with an issue link and a reason. Test fixtures under
// ci/consumers are exempt as fixtures. A call is read from its literal argument list on one line (`"git", [..., "clone"`, `git(repo, "clone"`,
// `git clone` in a shell script); comments are not read.
const SCRATCH_SCOPE = /(^|\/)scripts\/|^packages\/release\/|^ci\//;
const SCRATCH_FIXTURES = /^ci\/consumers\//;
const SCRATCH_SCRIPT = /\.(?:sh|bash|zsh|ps1|psm1|bat|cmd|mjs|cjs|js|py)$/i;
const gitVerb = (verb) => new RegExp(`(?:["']git["']\\s*,\\s*\\[[^\\]\\n]*["']${verb}["']|\\bgit\\s*\\([^\\n]*?["']${verb}["']|(?:^|[\\s;&|(])git\\s+(?:-\\S+\\s+)*${verb}\\b)`);
const SCRATCH_CLONE = gitVerb("clone");
const SCRATCH_ARCHIVE = gitVerb("archive");
const SCRATCH_WORKTREE = /(?:["']git["']\s*,\s*\[[^\]\n]*["']worktree["']\s*,\s*["']add["']|\bgit\s*\([^\n]*?["']worktree["']\s*,\s*["']add["']|(?:^|[\s;&|(])git\s+(?:-\S+\s+)*worktree\s+add\b)/;
const SCRATCH_OUTSIDE = new RegExp(`checkout-${"index"}\\b[^\\n]*--${"prefix"}|--work-tree[^\\n]*["'\\s]checkout["'\\s]|["']checkout["'][^\\n]*--work-tree`);
const SCRATCH_BUILD = /["'](?:cargo|pnpm|npm|xcodebuild|swift|tauri)["']\s*,\s*\[[^\]\n]*["'](?:build|test|install|check|clippy|run|pack)["']|\b(?:cargo|pnpm|npm)\s+(?:build|test|install|check|clippy|run)\b/;
/** A script line without its comment: a whole-line `//`, `#`, `*` or `/*` comment is blank, and so is a trailing ` // ...`. */
const codeLine = (line) => (/^\s*(?:\/\/|#|\*|\/\*)/.test(line) ? "" : line.replace(/\s\/\/\s.*$/, ""));
const SCRATCH_FIX = "build in the primary checkout through the gate (one warm build per app per host); if the file is the gate's own export, add it to scratchCheckoutAllowlist in ci/gate.config.json with its issue link and reason";

function scratchCheckout({ root, files }) {
  const out = [];
  const allowed = new Set();
  const list = readJson(root, "ci/gate.config.json")?.scratchCheckoutAllowlist;
  if (list !== undefined) {
    if (!Array.isArray(list)) out.push({ file: "ci/gate.config.json", subject: "allowlist", problem: "ci/gate.config.json scratchCheckoutAllowlist must be a list of { file, issue, reason }", fix: 'write [{ "file": "<path>", "issue": "<owner/repo#N>", "reason": "<why>" }]' });
    else list.forEach((entry, i) => {
      const ok = entry && typeof entry === "object" && typeof entry.file === "string" && entry.file && typeof entry.issue === "string" && ISSUE_LINK.test(entry.issue) && typeof entry.reason === "string" && entry.reason.trim();
      if (ok) allowed.add(entry.file);
      else out.push({ file: "ci/gate.config.json", subject: `allowlist[${i}]`, problem: `ci/gate.config.json scratchCheckoutAllowlist[${i}] needs a file, an issue link (#N, owner/repo#N or a GitHub issue URL) and a non-empty reason`, fix: "give the entry its issue link and reason, or remove it" });
    });
  }
  for (const file of files) {
    if (!scanned(file) || !SCRATCH_SCOPE.test(file) || SCRATCH_FIXTURES.test(file) || !SCRATCH_SCRIPT.test(file) || allowed.has(file)) continue;
    const text = readText(root, file);
    if (text === null) continue;
    const lines = text.split("\n").map(codeLine);
    const hit = (re) => lines.findIndex((l) => re.test(l)) + 1;
    const report = (kind, line, what) => out.push({ file, subject: kind, problem: `${file}:${line} ${what}`, fix: SCRATCH_FIX });
    let at;
    if ((at = hit(SCRATCH_CLONE))) report("git-clone", at, "runs `git clone`: a clone is a cold, separate checkout (Adrian: no clone, worktree or branch for a build; primary checkout, warm cache)");
    if ((at = hit(SCRATCH_WORKTREE))) report("git-worktree", at, "runs `git worktree add`: a worktree is a second checkout (Adrian: no clone, worktree or branch for a build)");
    if ((at = hit(SCRATCH_OUTSIDE))) report("git-checkout-outside", at, "checks files out into a path outside the repository (an index checkout with a prefix directory, or a separate --work-tree)");
    if ((at = hit(SCRATCH_ARCHIVE)) && hit(SCRATCH_BUILD)) report("git-archive-then-build", at, `runs \`git archive\` and, in the same file (line ${hit(SCRATCH_BUILD)}), a build, test, install, check, clippy, run or pack command: the extracted tree is built cold`);
  }
  return out;
}

// G24 (rightkit#1476, decided in #1472): RightKit's own packages are published from the local route without provenance, and an owned package
// is exempt from the provenance requirement exactly as it is from the 24-hour age wait. Where an app turns on pnpm `trustPolicy: no-downgrade`,
// the one sanctioned exemption is the name selector `@rightkit/*` in `trustPolicyExclude` (pnpm 11.12 parses trustPolicyExclude with the same
// createPackageVersionPolicy as minimumReleaseAgeExclude, which already takes `@rightkit/*`), written by the consumer generator
// (scripts/ci/npm-recipe-consumer.mjs). A per-version entry (`@rightkit/release@0.6.27 || 0.6.28 || 0.6.28`, hand-written, and already garbled
// in apps), a single exact version, a bare package name or a repeated selector is refused. Read from pnpm-workspace.yaml and package.json `pnpm`.
export const FIRST_PARTY_TRUST_POLICY_EXCLUDE = "@rightkit/*";

/** The scalar items of a top-level YAML list `key` (block or flow form), with their 1-based lines, or null when the key is absent. */
function yamlTopList(text, key) {
  const lines = String(text ?? "").split(/\r?\n/);
  const keyed = new RegExp(`^${key}\\s*:`);
  const at = lines.findIndex((l) => keyed.test(l));
  if (at < 0) return null;
  const unquote = (s) => { const t = s.trim().replace(/\s+#.*$/, ""); const m = /^(["'])(.*)\1$/.exec(t); return m ? m[2] : t; };
  const rest = lines[at].slice(lines[at].indexOf(":") + 1).replace(/\s+#.*$/, "").trim();
  const items = [];
  if (rest.startsWith("[")) {
    let flow = rest;
    for (let i = at + 1; !flow.includes("]") && i < lines.length; i++) flow += ` ${lines[i].trim()}`;
    const end = flow.indexOf("]");
    for (const item of flow.slice(1, end < 0 ? undefined : end).split(",")) if (unquote(item)) items.push({ value: unquote(item), line: at + 1 });
    return items;
  }
  for (let i = at + 1; i < lines.length; i++) {
    if (!lines[i].trim() || /^\s*#/.test(lines[i])) continue;
    const m = /^\s*-\s+(.*)$/.exec(lines[i]);
    if (!m) break;
    if (unquote(m[1])) items.push({ value: unquote(m[1]), line: i + 1 });
  }
  return items;
}

function trustPolicyExclude({ root, files }) {
  const out = [];
  for (const file of files) {
    if (!scanned(file)) continue;
    let items = null;
    if (/(^|\/)pnpm-workspace\.ya?ml$/.test(file)) items = yamlTopList(readText(root, file), "trustPolicyExclude");
    else if (/(^|\/)package\.json$/.test(file)) { const v = readJson(root, file)?.pnpm?.trustPolicyExclude; items = Array.isArray(v) ? v.filter((x) => typeof x === "string").map((value) => ({ value, line: 1 })) : null; }
    if (!items) continue;
    let sanctioned = 0;
    for (const { value, line } of items) {
      if (!/^\s*@rightkit/.test(value)) continue;
      if (value.trim() === FIRST_PARTY_TRUST_POLICY_EXCLUDE && ++sanctioned === 1) continue;
      const again = value.trim() === FIRST_PARTY_TRUST_POLICY_EXCLUDE;
      out.push({ file, subject: `${again ? "repeat:" : ""}${value.trim().slice(0, 100)}`, problem: `${file}:${line} trustPolicyExclude entry ${JSON.stringify(value)} ${again ? "repeats the sanctioned selector" : `is not the sanctioned form "${FIRST_PARTY_TRUST_POLICY_EXCLUDE}"`}: a per-version or per-name entry for an owned package is refused (rightkit#1476; owned packages carry no provenance requirement, rightkit#1472)`, fix: `replace every @rightkit entry of trustPolicyExclude with the single generated selector ${JSON.stringify(FIRST_PARTY_TRUST_POLICY_EXCLUDE)} (scripts/ci/npm-recipe-consumer.mjs writes it)` });
    }
  }
  return out;
}

// G29: the QA runner keeps a stash of the app binary and a pointer file under the app root (rightkit-qa binary.rs STASH_DIR, POINTER_FILE;
// `[ui] pointer_file` renames the pointer). Its first run of an installed-QA stage writes them into the snapshot. A commit that does not
// ignore them then has a snapshot that is no longer its tree: the broker fails the journeys build on its post-check (the client exits 125),
// and the stage ledger refuses the file at the end of qualify, after package, signing and notarization (Pulse 1386c633 and CodeRight
// 7622df951, 2026-11-26). The app root is the directory that holds both a release config and the runner's rightkit-qa.toml.
function qaStashIgnored({ root, files }) {
  const out = [];
  const configDirs = new Set(configFiles(files).map(dirOf));
  for (const file of files.filter((f) => /(^|\/)rightkit-qa\.toml$/.test(f) && scanned(f) && configDirs.has(dirOf(f)))) {
    const dir = dirOf(file);
    const text = readText(root, file) ?? "";
    const pointer = /^\s*pointer_file\s*=\s*"([^"]+)"/m.exec(text)?.[1] ?? ".rightkit-qa-app-binary";
    const under = (name) => (dir === "." ? name : `${dir}/${name}`);
    const wanted = [[under(".rightkit-qa-bin/host/app"), under(".rightkit-qa-bin/")], [under(pointer), under(pointer)]];
    let ignored;
    try { ignored = neutralIgnored({ dir: root, paths: wanted.map(([probe]) => probe) }); } catch { continue; } // git cannot answer here: the stage ledger still guards at the end
    for (const [probe, line] of wanted) {
      if (ignored.has(probe)) continue;
      out.push({ file, subject: line, problem: `${line} is not ignored by the commit's own ignore rules; the QA runner writes it under the app root during installed QA, so the snapshot stops being the commit's tree and qualification fails after the package stage`, fix: `add "${line}" to the commit's .gitignore` });
    }
  }
  return out;
}

// G30 (bogusyogi/rightkit#1830, first slice; Adrian 2026-11-27: "Where's The fucking Rk enforcement I clearly asked for"): Rust lint waivers
// (lint-waivers.mjs, ported from Legion's check-waivers; self-contained, no gate internals, so it can move to a dedicated lint package). One rule over every tracked .rs, Cargo.toml and .cargo/config(.toml) outside fixture trees:
//   lint-waiver-added  (compile tier) a file holds more waivers than it did at the anchor: the merge-base with origin/main, or, for a commit already on
//                      origin/main, its first parent. No file is stored or approved; a new file counts from zero. Moving a waiver to another file is adding one.
//                      With no anchor (no origin/main, no common history) it fails: it cannot tell what was added.
//   A release-tier rule refusing any waiver at all follows once each repository reports zero (Neon, 27 Nov: option B; Pulse's Mac qualify is not stopped meanwhile).
const waiverFiles = (files) => files.filter((f) => scanned(f) && waiverKindOf(f));
function waiverAnchor(repo, commit) {
  try {
    const tip = gitLookup(["cat-file", "-t", commit], { cwd: repo }).trim() === "commit" ? commit : git(["rev-parse", "HEAD"], { cwd: repo }).trim();
    const base = gitLookup(["merge-base", tip, "origin/main"], { cwd: repo }).trim();
    if (!base) return { anchor: null, why: "git merge-base with origin/main printed nothing" };
    if (base !== tip) return { anchor: base, how: "the merge-base with origin/main" };
    try { return { anchor: gitLookup(["rev-parse", tip + "^1"], { cwd: repo }).trim(), how: "its first parent (the commit is already on origin/main)" }; } catch { return { anchor: null, why: "the commit is on origin/main and has no parent" }; }
  } catch (error) { return { anchor: null, why: String(error.message).split("\n")[0] }; }
}
function lintWaiversAdded({ root, commit, files, repo }) {
  const at = waiverAnchor(repo, commit);
  if (!at.anchor) return [{ subject: "anchor", problem: "cannot tell which lint waivers this commit adds: " + at.why, fix: "fetch origin/main into this repository, then check again" }];
  const out = [];
  for (const file of waiverFiles(files)) {
    const now = waiversIn(readText(root, file) ?? "", waiverKindOf(file));
    if (!now.length) continue;
    let before = 0;
    try { before = waiversIn(git(["cat-file", "blob", at.anchor + ":" + file], { cwd: repo }), waiverKindOf(file)).length; } catch { before = 0; }
    if (now.length > before) out.push({ file, subject: file, problem: file + " holds " + now.length + " lint waiver(s), " + before + " at " + at.anchor.slice(0, 12) + " (" + at.how + "): " + (now.length - before) + " added (" + now.map((w) => "line " + w.line + ": " + w.reason).join("; ") + ")", fix: "remove the added waiver and fix what the lint points at; existing waivers are cleaned up by the repository's own chat and none may be added meanwhile" });
  }
  return out;
}

export const RULES = Object.freeze([
  { id: "lint-waiver-added", gap: "G30", run: lintWaiversAdded },
  { id: "eol-policy", gap: "G04", run: eolPolicy },
  { id: "qa-stash-ignored", gap: "G29", run: qaStashIgnored },
  { id: "file-url", gap: "G12", run: fileUrls },
  { id: "retired-alias", gap: "P11", run: retiredAlias },
  { id: "qa-platform", gap: "G13", run: qaPlatform },
  { id: "test-harness", gap: "G14", run: testHarness },
  { id: "scenario-skip", gap: "G15", run: scenarioSkip },
  { id: "release-config", gap: "G16", run: releaseConfig },
  { id: "skip-checks", gap: "G17", run: skipChecks },
  { id: "qa-dev-server", gap: "G18", run: qaDevServer },
  { id: "ffmpeg-release-escape", gap: "G19", run: ffmpegReleaseEscape },
  { id: "switches-inventory", gap: "G20", run: switchesInventory },
  { id: "speech-link", gap: "G21", run: speechLink },
  { id: "e2e-under-cargo-test", gap: "G22", run: e2eUnderCargoTest },
  { id: "scratch-checkout", gap: "G23", run: scratchCheckout },
  { id: "trust-policy-exclude", gap: "G24", run: trustPolicyExclude },
  { id: "commit-citations", gap: "G28", run: ({ repo, commit }) => commitCitations({ repo, commit }) },
  { id: "suite-key-literal", gap: "C3-04", run: ({ root, files }) => suiteKeyLiteral(root, files) },
  { id: "suite-updater-key", gap: "C3-14", run: ({ root, files }) => suiteUpdaterKey(root, files) },
  { id: "engine-record-store", gap: "C3-05", run: ({ root, files }) => engineRecordStore(root, files) },
  ...EARLY_CHECK_RULES,
  ...SHELL_CONTRACT_RULES,
  ...CONSUMER_CONTRACT_RULES,
  ...CONSUMER_INPUT_RULES,
  ...CONSUMER_SOURCE_RULES,
  ...LEGION_SEMANTIC_RULES,
  ...CONSUMER_POLICY_RULES,
  ...SOURCE_CLOSURE_RULES,
  ...OWNERSHIP_CLASS_RULES,
]);

// ---- tiers --------------------------------------------------------------------------------------------------------------------------
//
// Adrian, 2026-10-26: the apps lost every build route on 2026-10-25 and must build again through the one door before any new rule is
// asked of them. The compile tier is the rule set every app was green on when it last built through the gate: the rules @rightkit/release
// 0.6.6 published. Every rule added since (consumer, shell, Legion, ownership and source-closure contracts) is release-tier until the
// synthesis waves make it true in every app, and is promoted here, in RightKit, never per app and never through a baseline.
//   compile  gates compile admission: the RustRight broker, rightkit-gate check, --to compile|package, right-release build|dev|test.
//   release  the whole set: --to qualify|release and every right-release command that qualifies, signs, ships or uploads.
export const TIERS = Object.freeze(["compile", "release"]);
export const COMPILE_TIER_IDS = Object.freeze(new Set([
  "eol-policy", "file-url", "retired-alias", "qa-platform", "test-harness", "scenario-skip", "release-config", "skip-checks",
  "qa-dev-server", "ffmpeg-release-escape", "switches-inventory", "speech-link", "e2e-under-cargo-test",
  // rightkit#1221 asks for a compile-tier rule: the primary-checkout rule is Adrian's standing one, and a script that clones is refused before any compile.
  "scratch-checkout",
  // bogusyogi/rightkit#1830: no new lint waiver from the first compile on. It is true in every app on the day it ships (it judges only what a commit adds).
  "lint-waiver-added",
  // Adrian, 30 Nov 2026: what a compile would only find out later is judged before it (early-checks.mjs). The two release-tier early checks
  // (version-already-sealed, sign-receipt-in-snapshot) are not listed: they judge the package and qualify runs, which is where they were refused.
  "qa-runner-pin-mismatch", "lint-table-not-adopted", "rightkit-pin-behind-feed", "preseal-script-missing",
]));
/** The tier a rule runs from: compile for the 0.6.6 set, release for everything added since. */
export const tierOf = (rule) => (COMPILE_TIER_IDS.has(rule.id) ? "compile" : "release");
/** The rules a tier runs: the compile tier is a subset, the release tier is every rule. Unknown tiers throw. */
export function rulesForTier(tier, rules = RULES) {
  if (!TIERS.includes(tier)) throw new Error(`tier must be compile or release, not ${JSON.stringify(tier)}`);
  return tier === "release" ? rules : rules.filter((rule) => tierOf(rule) === "compile");
}

// ---- export: the committed files, by git alone ----------------------------------------------------------------------------------

/** The path a tree entry is written to. A tree is untrusted bytes: nothing may land outside `dest` or inside a `.git`. */
export function exportTarget(dest, rel) {
  const parts = rel.split("/");
  const unsafe = !rel || rel.startsWith("/") || rel.includes("\0") || parts.some((s) => s === "" || s === "." || s === ".." || s.toLowerCase() === ".git")
    || (process.platform === "win32" && /[\\:]/.test(rel));
  if (unsafe) throw new Error(`refusing to export the unsafe path ${JSON.stringify(rel)}`);
  return path.join(dest, ...parts);
}

const BATCH_BYTES = 64 * 1024 * 1024;

/**
 * Write every file of `commit` (a commit or tree id) under `dest`: `git ls-tree -r -z -l` names them, `git cat-file --batch`
 * returns the bytes (in batches of at most `batchBytes`, 64 MiB), node fs writes them. The bytes are the committed blobs: no smudge filter, no
 * eol conversion and no export-ignore, so every host sees the same tree. A symlink becomes a file holding its target (as
 * core.symlinks=false does) and a submodule an empty directory. Returns the repository paths as `ls-tree` lists them.
 */
export function exportCommit(repo, commit, dest, { batchBytes = BATCH_BYTES } = {}) {
  const entries = git(["ls-tree", "-r", "-z", "-l", commit], { cwd: repo }).split("\0").filter(Boolean).map((record) => {
    const tab = record.indexOf("\t");
    const m = /^(\d+) (\w+) ([0-9a-f]{40,64}) +(\d+|-)$/.exec(record.slice(0, Math.max(0, tab)));
    if (!m) throw new Error(`unexpected git ls-tree output: ${JSON.stringify(record.slice(0, 120))}`);
    return { mode: m[1], type: m[2], oid: m[3], size: m[4] === "-" ? 0 : Number(m[4]), path: record.slice(tab + 1) };
  });
  fs.mkdirSync(dest, { recursive: true });
  const blobs = new Map();
  for (const entry of entries) {
    const target = exportTarget(dest, entry.path);
    if (entry.type === "commit") { fs.mkdirSync(target, { recursive: true }); continue; } // a submodule: git archive makes the directory too
    if (entry.type !== "blob") throw new Error(`unexpected ${entry.type} ${JSON.stringify(entry.path)} in the tree`);
    if (!blobs.has(entry.oid)) blobs.set(entry.oid, { size: entry.size, targets: [] });
    blobs.get(entry.oid).targets.push({ target, mode: entry.mode === "100755" && process.platform !== "win32" ? 0o755 : 0o644 });
  }
  const oids = [...blobs.keys()];
  for (let from = 0; from < oids.length;) {
    let to = from, bytes = 0;
    while (to < oids.length && (to === from || bytes + blobs.get(oids[to]).size <= batchBytes)) bytes += blobs.get(oids[to++]).size;
    const batch = oids.slice(from, to);
    from = to;
    const out = git(["cat-file", "--batch"], { cwd: repo, input: Buffer.from(`${batch.join("\n")}\n`), encoding: "buffer", maxBuffer: bytes + batch.length * 128 + 1024 * 1024 });
    let at = 0;
    for (const oid of batch) {
      const eol = out.indexOf(10, at);
      const header = eol < 0 ? "" : out.toString("latin1", at, eol);
      const m = /^([0-9a-f]+) blob (\d+)$/.exec(header);
      if (!m || m[1] !== oid) throw new Error(`git cat-file did not return blob ${oid}: ${JSON.stringify(header.slice(0, 120))}`);
      const end = eol + 1 + Number(m[2]);
      const body = out.subarray(eol + 1, end);
      at = end + 1;
      for (const { target, mode } of blobs.get(oid).targets) {
        fs.mkdirSync(path.dirname(target), { recursive: true });
        fs.writeFileSync(target, body, { mode });
      }
    }
  }
  return entries.map((entry) => entry.path);
}

/** The repository paths of `commit` as `git ls-tree -r` lists them (files and submodule directories), without reading a blob or writing anything. */
export function listCommitFiles(repo, commit) {
  return git(["ls-tree", "-r", "-z", "--name-only", commit], { cwd: repo }).split("\0").filter(Boolean);
}

/**
 * The tree a compile of `repo` would see, written under `dest`: HEAD plus every tracked and untracked, non-ignored file as it is
 * on disk, put through a throwaway index (the repository's own index is never touched; the blobs land in its object store).
 * Returns { tree, files }.
 */
export function exportWorktree(repo, dest) {
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "rk-check-index-"));
  try {
    const env = gitEnv({ GIT_INDEX_FILE: path.join(scratch, "index") });
    const run = (args) => git(args, { cwd: repo, env, maxBuffer: 64 * 1024 * 1024 }).trim();
    run(["read-tree", "HEAD"]);
    run(["add", "-A"]);
    const tree = run(["write-tree"]);
    return { tree, files: exportCommit(repo, tree, dest) };
  } finally { fs.rmSync(scratch, { recursive: true, force: true }); }
}

/** True when HEAD of `repo` is a branch that has no commit yet (just after `git init`, or an orphan branch before its first commit). */
export function hasNoCommit(repo) {
  const head = spawnSync("git", ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"], { cwd: repo, env: gitEnv(), encoding: "utf8" });
  if (head.error || head.status === 0) return false;
  const branch = spawnSync("git", ["symbolic-ref", "--quiet", "HEAD"], { cwd: repo, env: gitEnv(), encoding: "utf8" });
  return !branch.error && branch.status === 0;
}

/** The commit or tree id `rev` names in `repo`; commit refs keep their commit identity. */
export function resolveCommit(repo, rev) {
  if (String(rev).startsWith("-")) throw new Error(`${JSON.stringify(rev)} is not a revision`);
  // Admission can name a dirty, captured tree with no commit. Peel tags without converting a commit to its tree: release
  // callers still check HEAD's commit, while the broker checks exactly its captured tree, never a live or HEAD fallback.
  const resolved = git(["rev-parse", "--verify", "--end-of-options", String(rev)], { cwd: repo }).trim();
  const object = git(["rev-parse", "--verify", `${resolved}^{}`], { cwd: repo }).trim();
  const type = git(["cat-file", "-t", object], { cwd: repo }).trim();
  if (type !== "commit" && type !== "tree") throw new Error(`${JSON.stringify(rev)} is not a commit or tree (got ${type})`);
  return object;
}

/** Run the selected rules over an exported tree. Returns { failures: [{ rule, gap, problem, fix, file?, subject?, identity? }], timings }. */
export function runRules({ root, commit, files, repo = process.cwd(), only = null, rules = RULES, now = new Date(), tier = null }) {
  const failures = [];
  const timings = [];
  for (const rule of rules) {
    if (only && !only.includes(rule.id)) continue;
    const started = Date.now();
    let found;
    try { found = rule.run({ root, commit, files, repo, now, tier }); }
    catch (error) { found = [{ problem: `the rule itself failed: ${error.message}` }]; }
    timings.push({ rule: rule.id, ms: Date.now() - started, failures: found.length });
    for (const f of found) failures.push({ rule: rule.id, gap: rule.gap, ...f, ...(f.file && f.subject !== undefined ? { identity: `${rule.id}|${f.file}|${f.subject}` } : {}) });
  }
  return { failures, timings };
}

// ---- the ratchet ------------------------------------------------------------------------------------------------------------------

export const APP_BASELINE_FILE = ".rightkit/app-check-baseline.json";
export const CENTRAL_BASELINE_FILE = "ci/app-check-baseline.json";

/**
 * The entries RightKit's central baseline lists for `repoKey`, as [{ id, issue?, approvedBy? }]; throws on a file that is not
 * { known: { <key>: [entry] } }. An entry is an identity string (the original form: it carries no approver) or { id, issue, approvedBy }
 * (the form an entry added since the merge-base with origin/main must take: see baselineGrowth, rightkit#1251).
 */
export function baselineKnownEntries(text, repoKey) {
  if (text === null) return [];
  const known = JSON.parse(text)?.known;
  const entryOk = (e) => typeof e === "string" || (e && typeof e === "object" && !Array.isArray(e) && typeof e.id === "string" && (e.issue === undefined || typeof e.issue === "string") && (e.approvedBy === undefined || typeof e.approvedBy === "string"));
  if (!known || typeof known !== "object" || Array.isArray(known) || !Object.values(known).every((v) => Array.isArray(v) && v.every(entryOk))) throw new Error('expected { "known": { "<repo>": ["<identity>" | { "id": "<identity>", "issue": "<repo#number>", "approvedBy": "<person>" }, ...] } }');
  return (known[repoKey] ?? []).map((e) => (typeof e === "string" ? { id: e } : { id: e.id, issue: e.issue, approvedBy: e.approvedBy }));
}

/** The identities RightKit's central baseline lists for `repoKey`; throws on a file that is not { known: { <key>: [entry] } }. */
export const baselineKnown = (text, repoKey) => baselineKnownEntries(text, repoKey).map((e) => e.id);

// Baseline growth (rightkit#1251): an entry added since the merge-base with origin/main is a new silence, and a silence needs an
// anchor that is not the finding's own author: the person who approved it and the issue that tracks it.
/** An issue reference an added entry may cite: #N, repo#N, owner/repo#N, or a GitHub issue URL. */
const ISSUE_LINK = /#\d+\b|github\.com\/[\w.-]+\/[\w.-]+\/(?:issues|pull)\/\d+/;
/** Names that are agents, not a person: an agent cannot approve its own baseline entry. */
const AGENT_APPROVER = /^\s*(?:claude|codex|legion|agent|ai|bot|orchestrator|oracle|sage|alchemist|gpt|assistant|copilot)\b/i;
export const BASELINE_GROWTH_RULE = "a baseline entry added since the merge-base with origin/main needs approvedBy (the person who approved the silence, never an agent) and an issue link (#N, owner/repo#N or a GitHub issue URL)";

/**
 * The baseline file as it stood at the merge-base of `rev` and origin/main, read from the git repository at `dir`:
 * { anchor: <sha>, text: <string | null: the file did not exist there> }, or { anchor: null, why } when there is no such anchor
 * (no origin/main ref, or no common history). A tree (a captured worktree) is anchored through HEAD.
 */
export function baselineAtMergeBase(dir, rev, file) {
  try {
    const tip = gitLookup(["cat-file", "-t", rev], { cwd: dir }).trim() === "commit" ? rev : "HEAD";
    const anchor = gitLookup(["merge-base", tip, "origin/main"], { cwd: dir }).trim();
    if (!anchor) return { anchor: null, why: "git merge-base printed nothing" };
    let text = null;
    try { text = git(["cat-file", "blob", `${anchor}:${file}`], { cwd: dir }); } catch { text = null; }
    return { anchor, text };
  } catch (error) { return { anchor: null, why: error.message.split("\n")[0] }; }
}

/** The identities a baseline text lists at the merge-base: an app file's known[].id, or the central file's known[repoKey]. */
function baselineIdsOf(text, { repoKey, app }) {
  if (text === null) return new Set();
  try {
    const known = JSON.parse(text)?.known;
    if (app) return new Set(Array.isArray(known) ? known.map((e) => e?.id).filter((id) => typeof id === "string") : []);
    return new Set(baselineKnownEntries(text, repoKey).map((e) => e.id));
  } catch { return new Set(); }
}

/** The entries that grew the baseline without an approver and an issue link: [{ id, problem }]. `before` is baselineAtMergeBase's text. */
export function baselineGrowth(entries, beforeText, { repoKey, app }) {
  const before = baselineIdsOf(beforeText, { repoKey, app });
  const out = [];
  for (const entry of entries) {
    if (before.has(entry.id)) continue;
    const missing = [];
    if (typeof entry.approvedBy !== "string" || !entry.approvedBy.trim()) missing.push("approvedBy");
    else if (AGENT_APPROVER.test(entry.approvedBy)) missing.push(`approvedBy (${JSON.stringify(entry.approvedBy)} is an agent, not a person)`);
    if (typeof entry.issue !== "string" || !ISSUE_LINK.test(entry.issue)) missing.push("an issue link");
    if (missing.length) out.push({ id: entry.id, problem: `needs ${missing.join(" and ")}` });
  }
  return out;
}

/** The longest an app baseline entry may stay tolerated: its sunset is at most this many days after its own `added` date. */
export const APP_BASELINE_MAX_DAYS = 90;
/** The rule for an app baseline entry, as the messages state it. */
/** The sentence an expired entry's EXPIRED line and its finding's FAIL line both carry. */
const APP_BASELINE_EXPIRY_RULE = `an app baseline entry is tolerated for at most ${APP_BASELINE_MAX_DAYS} days after its added date`;
export const APP_BASELINE_RULE = `an app baseline entry needs a non-empty issue, an added date and a sunset date (YYYY-MM-DD, UTC); added is not later than today, and sunset is not before added and at most ${APP_BASELINE_MAX_DAYS} days after it`;

const DAY_MS = 24 * 60 * 60 * 1000;
/** `text` (YYYY-MM-DD) when it is a real calendar date, else null. */
const realDate = (text) => {
  if (typeof text !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(text)) return null;
  const date = new Date(`${text}T00:00:00Z`);
  return Number.isNaN(date.getTime()) || date.toISOString().slice(0, 10) !== text ? null : text;
};
/** The date `days` after `text` (YYYY-MM-DD, UTC), as YYYY-MM-DD. */
export const addDays = (text, days) => new Date(Date.parse(`${text}T00:00:00Z`) + days * DAY_MS).toISOString().slice(0, 10);

/**
 * An app's own baseline, { schema: 1, known: [{ id, issue, added, sunset }] }, as its entries; throws on any other shape or on an
 * entry that breaks APP_BASELINE_RULE. `today` (YYYY-MM-DD, UTC) is the latest an `added` date may be.
 */
export function appBaselineEntries(text, { today = new Date().toISOString().slice(0, 10) } = {}) {
  const data = JSON.parse(text);
  if (data?.schema !== 1 || !Array.isArray(data.known)) throw new Error('expected { "schema": 1, "known": [{ "id": "<identity>", "issue": "<repo#number>", "added": "YYYY-MM-DD", "sunset": "YYYY-MM-DD" }, ...] }');
  const seen = new Set();
  return data.known.map((entry, i) => {
    const at = `known[${i}]`;
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) throw new Error(`${at} must be an object with id, issue, added and sunset`);
    if (typeof entry.id !== "string" || !entry.id) throw new Error(`${at}.id must be a finding identity`);
    if (typeof entry.issue !== "string" || !entry.issue.trim()) throw new Error(`${at}.issue must name the issue that tracks ${entry.id}; ${APP_BASELINE_RULE}`);
    const added = realDate(entry.added);
    if (!added) throw new Error(`${at}.added must be the date the entry was added, YYYY-MM-DD; ${APP_BASELINE_RULE}`);
    if (added > today) throw new Error(`${at}.added ${added} is later than today (${today}, UTC); ${APP_BASELINE_RULE}`);
    const sunset = realDate(entry.sunset);
    if (!sunset) throw new Error(`${at}.sunset must be a date, YYYY-MM-DD; ${APP_BASELINE_RULE}`);
    if (sunset < added) throw new Error(`${at}.sunset ${sunset} is before added ${added}; ${APP_BASELINE_RULE}`);
    const latest = addDays(added, APP_BASELINE_MAX_DAYS);
    if (sunset > latest) throw new Error(`${at}.sunset ${sunset} is more than ${APP_BASELINE_MAX_DAYS} days after added ${added} (the latest is ${latest}); ${APP_BASELINE_RULE}`);
    if (entry.approvedBy !== undefined && typeof entry.approvedBy !== "string") throw new Error(`${at}.approvedBy must be the name of the person who approved ${entry.id}`);
    if (seen.has(entry.id)) throw new Error(`${at} repeats ${entry.id}`);
    seen.add(entry.id);
    return { id: entry.id, issue: entry.issue, added, sunset, ...(entry.approvedBy !== undefined ? { approvedBy: entry.approvedBy } : {}) };
  });
}

/** The ratchet: split findings into `fresh` (fail), `known` (listed: reported, not failing) and `stale` (a listed identity that no
 * finding has any more; fails, so the list only shrinks). With `rules` (--only) only those rules' entries can be stale. */
export function applyBaseline(findings, known, rules = null) {
  const listed = new Set(known);
  const present = new Set(findings.map((f) => f.identity).filter(Boolean));
  return {
    fresh: findings.filter((f) => !(f.identity && listed.has(f.identity))),
    known: findings.filter((f) => f.identity && listed.has(f.identity)),
    stale: [...listed].filter((id) => !present.has(id) && (!rules || rules.includes(id.split("|")[0]))).sort(),
  };
}

const sameDirectory = (a, b) => { try { return fs.realpathSync(a) === fs.realpathSync(b); } catch { return path.resolve(a) === path.resolve(b); } };

/** RightKit's own checkout when this module is loaded from one (packages/release/app-check.mjs), else null: an installed package has none. */
export function rightkitCheckout(here = HERE) {
  const root = path.resolve(here, "..", "..");
  const inPackages = path.basename(here) === "release" && path.basename(path.dirname(here)) === "packages";
  return inPackages && fs.existsSync(path.join(root, "scripts", "preflight.mjs")) && fs.existsSync(path.join(root, CENTRAL_BASELINE_FILE)) ? root : null;
}

/** The baseline for one run: { entries: [{ id, issue?, added?, sunset? }], listedIn }. `root` is the exported tree. Throws { file, message }. */
function loadBaseline({ explicit, root, central, repoKey, today }) {
  let file = explicit ? path.resolve(explicit) : null;
  try {
    let text = null;
    let fromApp = false;
    if (file) text = fs.readFileSync(file, "utf8");
    else if ((text = readText(root, APP_BASELINE_FILE)) !== null) { file = APP_BASELINE_FILE; fromApp = true; }
    else if (central) {
      file = path.join(central, CENTRAL_BASELINE_FILE);
      try { text = fs.readFileSync(file, "utf8"); } catch (e) { if (e.code !== "ENOENT") throw e; }
    }
    // The app's own file is always read as an app baseline (an issue, an added date and a sunset per entry, appBaselineEntries refuses
    // any other shape): sniffing its shape would let an app write the central { known: { "<repo>": [...] } } form, which carries
    // no dates, and silence a finding for good.
    if (fromApp || (text !== null && Array.isArray(JSON.parse(text)?.known))) return { entries: appBaselineEntries(text, { today }), listedIn: `${APP_BASELINE_FILE} known`, listedFile: APP_BASELINE_FILE };
    return { entries: baselineKnownEntries(text, repoKey), listedIn: `${CENTRAL_BASELINE_FILE} known["${repoKey}"]`, listedFile: CENTRAL_BASELINE_FILE };
  } catch (error) { throw Object.assign(new Error(error.message), { file }); }
}

// ---- the check ---------------------------------------------------------------------------------------------------------------------

/**
 * Check one repository. `mode` is "commit" (the commit or captured tree named by `commit`, default HEAD) or "worktree" (what a compile would
 * see). Returns { findings (failing), known (tolerated by the baseline), stale (identities), expired ([{ id, issue, added, sunset }]),
 * found (every finding), exitCode, lines, text (stdout), errLines, errText (stderr) }; nothing is printed.
 * `rules` is the rule list (this module's, or RightKit's preflight adds its own), `label` prefixes the summary, `central` is the
 * RightKit checkout whose ci/app-check-baseline.json is the last baseline resort (null: none), `now` dates the sunsets.
 * `refuse` lists rules whose findings the baseline cannot excuse here, because the build refuses them whatever the baseline says
 * (BUILD_REFUSES); a listed one fails like a new one.
 */
export function runAppCheck({ repo, mode = "commit", commit, only = null, baseline, printBaseline = false, rules = RULES, tier = null, label = "check", repoKey, central = rightkitCheckout(), now = new Date(), refuse = [], snapshot = null } = {}) {
  const lines = [];
  const errLines = [];
  // An ownership finding is excused only by a ratified ruling (appAmendments, with approvedBy), never by a baseline (rightkit#1299).
  refuse = [...new Set([...refuse, ...RATIFICATION_ONLY])];
  if (tier !== null && !TIERS.includes(tier)) { errLines.push(`${label}: --rule-tier must be compile or release, not ${JSON.stringify(tier)}`); return { findings: [], known: [], stale: [], expired: [], found: [], exitCode: 2, lines, text: "", errLines, errText: errLines.join("\n") }; }
  const finish = (exitCode, extra = {}) => ({ findings: [], known: [], stale: [], expired: [], unapproved: [], found: [], ...extra, exitCode, lines, text: lines.join("\n"), errLines, errText: errLines.join("\n") });
  const unknown = only?.filter((id) => !rules.some((r) => r.id === id)) ?? [];
  if (unknown.length) { errLines.push(`${label}: unknown rule(s): ${unknown.join(", ")} (see --list)`); return finish(2); }
  // --only is a view over the whole set. Otherwise the tier decides which rules run: the compile tier by default over the registry, or
  // the tier the caller named over any list; a caller-supplied rule list with no tier runs as given (tests, custom seams), labelled "selected".
  const tiered = !only && (tier !== null || rules === RULES);
  if (tiered) rules = rulesForTier(tier ?? "compile", rules);
  const tierLabel = tiered ? `${tier ?? "compile"} tier` : "selected";
  if (mode !== "commit" && mode !== "worktree") { errLines.push(`${label}: mode must be commit or worktree, not ${JSON.stringify(mode)}`); return finish(2); }
  if (mode === "worktree" && commit) { errLines.push(`${label}: --worktree and --commit are exclusive`); return finish(2); }
  repo = path.resolve(repo ?? process.cwd());
  // The baseline is keyed by the checked repository's name; a RightKit checkout is "rightkit" wherever it was cloned.
  const key = repoKey ?? (central && sameDirectory(repo, central) ? "rightkit" : path.basename(repo).toLowerCase());
  const started = Date.now();
  let checked, files, root;
  // `snapshot` (the gate's own directory holding exactly `commit`'s tree, verified by the caller) is read in place: no export, no copy of the
  // source, nothing written under the temporary directory, and the directory is never removed here (docs/GATE-CONTRACT.md, 2026-10-29).
  const inPlace = snapshot !== null && mode === "commit";
  try {
    if (inPlace) {
      root = path.resolve(snapshot);
      checked = resolveCommit(repo, commit ?? "HEAD");
      files = listCommitFiles(repo, checked);
    } else {
      root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-check-"));
      if (mode === "worktree") ({ tree: checked, files } = exportWorktree(repo, root));
      else { checked = resolveCommit(repo, commit ?? "HEAD"); files = exportCommit(repo, checked, root); }
    }
  } catch (error) {
    // HEAD is what both modes start from: a repository that has no commit yet has nothing to read, and "commit first" is the fix.
    const unborn = (mode === "worktree" || (commit ?? "HEAD") === "HEAD") && hasNoCommit(repo);
    errLines.push(unborn ? `${label}: the repository has no commit yet; commit first` : `${label}: could not export the commit to check: ${error.message}`);
    if (root && !inPlace) fs.rmSync(root, { recursive: true, force: true });
    return finish(2);
  }
  try {
    // `tier` reaches a rule that judges differently at the two tiers (lint-table-not-adopted tolerates an `adopting` entry at compile only); null when --only or a caller's own list ran.
    const { failures: found } = runRules({ root, commit: checked, files, repo, only, rules, now, tier: tiered ? (tier ?? "compile") : tier });
    if (printBaseline) {
      lines.push(JSON.stringify([...new Set(found.map((f) => f.identity).filter(Boolean))].sort(), null, 2));
      const unkeyed = found.filter((f) => !f.identity).length;
      if (unkeyed) errLines.push(`${label}: ${unkeyed} finding(s) of rules without an identity are not baselineable and are not listed`);
      return finish(0, { found });
    }
    // An entry past its sunset is no longer tolerated: its finding fails like any other, and the entry itself is reported.
    const today = now.toISOString().slice(0, 10);
    let listed;
    try { listed = loadBaseline({ explicit: baseline, root, central, repoKey: key, today }); }
    catch (error) { errLines.push(`${label}: cannot read the baseline ${error.file}: ${error.message}`); return finish(2); }
    const ranIds = new Set(only ?? rules.map((r) => r.id));
    const ran = (id) => ranIds.has(id.split("|")[0]);
    const pastSunset = (entry) => entry.sunset !== undefined && entry.sunset < today;
    const expired = listed.entries.filter((entry) => pastSunset(entry) && ran(entry.id));
    // A baseline entry of a rule this tier did not run is neither known nor stale here: the release tier judges it.
    const applied = applyBaseline(found, listed.entries.filter((entry) => !pastSunset(entry)).map((entry) => entry.id), [...ranIds]);
    const refused = applied.known.filter((f) => refuse.includes(f.rule)).map((f) => ({ ...f, problem: `${f.problem} (the baseline lists it, but the build refuses it)` }));
    const lapsed = new Map(expired.map((entry) => [entry.id, entry]));
    const fresh = [...applied.fresh.map((f) => (f.identity && lapsed.has(f.identity) ? { ...f, problem: `${f.problem} (its baseline entry expired: sunset ${lapsed.get(f.identity).sunset}; ${APP_BASELINE_EXPIRY_RULE})` } : f)), ...refused];
    const known = applied.known.filter((f) => !refuse.includes(f.rule));
    const { stale } = applied;
    // Growth (rightkit#1251): an entry added since the merge-base with origin/main needs approvedBy and an issue link. An explicit
    // --baseline file is a caller's own and has no anchor; the app's file is anchored in the checked repository, the central file in
    // the RightKit checkout. With no origin/main to anchor to, the run says so rather than pass silently.
    let unapproved = [];
    if (!baseline && listed.entries.length) {
      const app = listed.listedFile === APP_BASELINE_FILE;
      const dir = app ? repo : central;
      const anchored = dir ? baselineAtMergeBase(dir, app ? checked : "HEAD", listed.listedFile) : { anchor: null, why: "no RightKit checkout holds the central baseline" };
      if (anchored.anchor === null) lines.push(`NOTE baseline growth was not checked: no merge-base with origin/main (${anchored.why}); ${BASELINE_GROWTH_RULE}`);
      else unapproved = baselineGrowth(listed.entries, anchored.text, { repoKey: key, app }).map((g) => ({ ...g, anchor: anchored.anchor }));
    }
    for (const f of fresh) {
      lines.push(`FAIL ${f.rule} (${f.gap}): ${f.problem}`);
      if (f.fix) lines.push(`     fix: ${f.fix}`);
    }
    for (const f of known) lines.push(`KNOWN ${f.rule}: ${f.problem}`);
    for (const id of stale) lines.push(`STALE baseline entry ${id}: no longer found in ${key}; remove it from ${listed.listedIn}`);
    for (const g of unapproved) lines.push(`UNAPPROVED baseline entry ${g.id}: added since the merge-base with origin/main (${g.anchor.slice(0, 12)}) and ${g.problem}; ${BASELINE_GROWTH_RULE}; or fix the finding and drop the entry from ${listed.listedIn}`);
    for (const e of expired) lines.push(`EXPIRED baseline entry ${e.id}: sunset ${e.sunset} has passed (${e.issue}); ${APP_BASELINE_EXPIRY_RULE}${e.added ? ` (${e.added})` : ""}; fix the finding and remove the entry from ${listed.listedIn}`);
    const ruleCount = only ? only.length : rules.length;
    const seconds = ((Date.now() - started) / 1000).toFixed(1);
    const problems = fresh.length + stale.length + expired.length + unapproved.length;
    const result = { findings: fresh, known, stale, expired, unapproved, found };
    if (problems) {
      lines.push(`${label}: ${problems} problem(s) in ${checked.slice(0, 12)} (${ruleCount} rules, ${tierLabel}, ${seconds}s${known.length ? `, ${known.length} known` : ""}). Each would refuse later in CI or publication; fix and commit, then push.`);
      return finish(1, result);
    }
    lines.push(`${label}: ${checked.slice(0, 12)} passed ${ruleCount} rules (${tierLabel}) in ${seconds}s${known.length ? ` (${known.length} known finding(s) in ${listed.listedFile}; fix them, then remove their entries)` : ""}`);
    return finish(0, result);
  } finally {
    if (!inPlace) fs.rmSync(root, { recursive: true, force: true });
  }
}

// ---- which right-release commands run the check ------------------------------------------------------------------------------------

/** Commands that compile, package, sign, ship or inspect a release run the check first, in-process, and start nothing when it is red.
 * "commit" checks HEAD (what is built, packaged, signed and uploaded); "worktree" checks what a compile or the doctor would see
 * (the commands a person runs against the tree on disk: dev, doctor, test, stage-sidecar, sign-dev-artifact). There is no flag that
 * skips it. Each was found by reading the command's module and its callers (a compile, a package or a signing step that a person or an
 * agent can start from the CLI): test runs the app's suites (cargo, vitest) so it is dev-like; web-build is `build --web` and
 * checks as it does; swift-package packages and signs; recipe-build runs the Tauri build of a package recipe; stage-sidecar builds
 * the sidecar crates through the broker (apps run it from their own scripts, so it is dev-like); sign-candidate signs;
 * sign-dev-artifact signs a CI dev artifact from the checked-out repository (the dev-mac-sign and sign-existing jobs run it there),
 * so it checks the tree on disk; `addon build` runs the add-on's own target.build.cmd (a compile), then signs and seals the output of
 * HEAD, so it checks HEAD. A key with a space names a subcommand: "addon build" guards `right-release addon build` and no other
 * `addon` form (see UNCHECKED_COMMANDS). */
export const CHECKED_COMMANDS = new Map([
  ["release", "commit"], ["build", "commit"], ["package", "commit"], ["dev", "worktree"], ["qa", "commit"], ["upload", "commit"],
  ["publish", "commit"], ["publish-update", "commit"], ["github", "commit"], ["doctor", "worktree"],
  ["sign-windows", "commit"], ["sign-updater", "commit"], ["create-mac-updater", "commit"],
  ["test", "worktree"], ["web-build", "commit"], ["swift-package", "commit"], ["recipe-build", "commit"], ["assemble-app", "commit"], ["stage-sidecar", "worktree"], ["stage-xcframework", "worktree"], ["sign-candidate", "commit"],
  ["addon build", "commit"], ["sign-dev-artifact", "worktree"], ["direct-release finalize", "commit"],
]);

/** The key of CHECKED_COMMANDS an invocation matches, or null: `<command> <subcommand>` when that pair is listed, else the command. */
export function checkedCommandOf(args) {
  const [first, second] = args;
  if (!first) return null;
  if (second && CHECKED_COMMANDS.has(`${first} ${second}`)) return `${first} ${second}`;
  return CHECKED_COMMANDS.has(first) ? first : null;
}

/** Rules whose findings a baseline cannot excuse before a build, doctor or release step: the build refuses them whatever the baseline
 * says (no switches inventory: the release-switches scan has nothing to prove against), so tolerating one only moves the failure
 * minutes into the build. */
export const BUILD_REFUSES = Object.freeze(["switches-inventory", "version-already-sealed", "sign-receipt-in-snapshot"]);
/** Rules no baseline excuses at any door (rightkit#1299, GATE-CONTRACT [GC-T19]): an ownership finding (OW-05, OW-06) is excused only by a
 * ratified ruling in RightKit (appAmendments.<app> in ownership-mandatory-set.json, each entry with approvedBy), the only path to an app's
 * exception ledger being accepted. Both are release-tier rules: the dev and test doors do not run them, qualify and release do. */
export const RATIFICATION_ONLY = Object.freeze(["mandatory-foundation", "ownership-exceptions"]);

/** The checked commands that qualify, sign, ship or upload: they owe the release tier (every rule). The rest owe the compile tier. */
export const RELEASE_TIER_COMMANDS = Object.freeze(new Set(["release", "upload", "publish", "publish-update", "github", "sign-windows", "sign-updater", "create-mac-updater", "sign-candidate", "direct-release finalize"]));
/** `qa --stage installed` qualifies the sealed build and owes the release tier; any other `qa` stage owes the compile tier (`qa --stage source` is refused, GATE-CONTRACT GC-A07). */
export const tierForCommand = (name, args = []) => (name === "qa" ? (args.includes("installed") ? "release" : "compile") : RELEASE_TIER_COMMANDS.has(name) ? "release" : "compile");

/** Every other right-release command, each with why the check does not guard it. A command that is in neither map fails the
 * classification test in app-check.test.mjs, so a new command cannot appear unclassified. */
export const UNCHECKED_COMMANDS = new Map([
  ["check", "is the check"],
  ["update", "runs @rightkit/outdated over the app's RightKit pins (right-update); reads no release inputs and builds nothing"],
  ["deps", "the shared dependency lane: reads and updates dependency pins, not the app's release inputs"],
  ["hardening", "scans artifacts named on the command line; reads no source tree"],
  ["harden", "alias of hardening"],
  ["hardeningscan", "alias of hardening"],
  ["engine-locate", "prints the verified path of an installed engine; reads no app source"],
  ["init", "renames the desktop template in place; there is no committed app to check yet"],
  ["pe", "inspects one PE file named on the command line"],
  ["icons", "packs PNG frames named on the command line"],
  ["signing-agent", "manages the host signing service; no app"],
  ["mirror-root-artifact", "copies artifacts a build already produced"],
  ["license-notices", "writes third-party notices; no release input"],
  ["toolchain", "installs a pinned toolchain on a runner; no app"],
  ["cargo-target", "prints the cargo target directory from an offline `cargo metadata --no-deps`; compiles nothing"],
  ["ownership", "the ownership scan is its own gate (pre-commit, admission)"],
  ["ownership-approval", "retired no-op"],
  ["ownership-report", "reports ownership across a workspace"],
  ["ownership-mandatory", "reports the mandatory owner set"],
  ["adoption-evidence", "validates a published manifest and an adoption record; a report"],
  ["bundle-scan", "scans bundles named on the command line"],
  ["check-release-dependencies", "reads dependency manifests; a report"],
  ["dist-scan", "scans a built web dist named on the command line"],
  ["identity-scan", "asserts the signature of a path named on the command line"],
  ["apple-profile-create", "provisioning-profile credentials; no app source"],
  ["ios-credentials", "stores or checks App Store Connect credentials; no app source"],
  ["hooks", "retires the git hooks an earlier release wrote (install-hook); writes none"],
  ["suite-doctor", "verifies the Right Suite contract tests; a report"],
  ["cache", "host build-cache maintenance"],
  ["disk", "host disk maintenance"],
  ["install-app", "installs a signed build made earlier"],
  ["dmg", "takes --app/--out paths, compiles nothing, has no repository"],
  ["apple", "renews a provisioning profile; no app source"],
  ["qualify", "qualifies RightKit crates; preflight and the hosted scans check RightKit"],
  ["inventory", "reports registry drift"],
  ["model", "promotes a runtime model artifact"],
  ["provision-model", "fetches the pinned model bytes a config declares into its resource directory and verifies each against its pin; reads no app source and compiles nothing"],
  ["addon", "every form but `addon build` (which is checked) compiles nothing: doctor validates the config, upload ships only what `addon build` sealed at HEAD, adopt verifies a downloaded add-on against a lock"],
  ["lsclean", "host LaunchServices cleanup"],
  ["generate-dmg-background", "generates an image"],
]);

/**
 * The places in the source that show the facts an UNCHECKED_COMMANDS reason states, for the commands whose reason is about the
 * source and not "a report" or "host maintenance": [file under packages/release, text that file must contain]. app-check.test.mjs
 * reads every place, so a reason cannot outlive the code it names. dmg: it needs --app, --out and --volname on the command line, and
 * dmg-build.test.mjs pins that `right-release dmg build` dispatches from a directory that is no repository (guarding it would turn
 * that dispatch into "needs a git repository"). addon: the forms other than build; upload ships only a seal whose manifest commit is
 * HEAD, which only `addon build` writes, and adopt takes a lock and an output directory.
 */
export const UNCHECKED_PROOF = new Map([
  ["dmg", [
    ["dmg-build.mjs", '"--app, --out & --volname are required"'],
    ["dmg-build.test.mjs", "installed CLI dispatches dmg build"],
  ]],
  ["addon", [
    ["addon-command.mjs", "manifest.commit !== commit) throw new Error(\"sealed add-on identity mismatch\")"],
    ["addon-command.mjs", '"adopt requires --lock and --output"'],
    ["addon-command.mjs", "run(target.build.cmd, target.build.args, root);"],
  ]],
]);

/** The mode `right-release <args>` must pass the check in, or null for a command the check does not guard. */
export function checkModeFor(args) {
  const [first, second] = args;
  if (!first) return null; // right-release alone prints help
  if (first.startsWith("-")) return ["-h", "--help", "-v", "--version"].includes(first) ? null : "commit"; // direct flags run `build <flags>`
  if (first === "publish" && ["cargo", "npm", "swift"].includes(second)) return null; // publishing a RightKit unit, not an app
  if (first === "qa" && second === "audit") return null; // a report
  if (first === "doctor" && args.includes("--all")) return null; // the suite contract test, no app
  const key = checkedCommandOf(args);
  return key ? CHECKED_COMMANDS.get(key) : null;
}

/** The directory whose git top-level is the app: --config's folder when given, else --app-root (recipe-build runs its plan there),
 * else `cwd`. */
export const appDirectory = (args, cwd) => {
  const valueOf = (flag) => {
    const i = args.findIndex((a) => a === flag || a.startsWith(`${flag}=`));
    return i < 0 ? null : args[i] === flag ? args[i + 1] : args[i].slice(flag.length + 1);
  };
  const config = valueOf("--config");
  if (config) return path.dirname(path.resolve(cwd, config));
  const appRoot = valueOf("--app-root");
  return appRoot ? path.resolve(cwd, appRoot) : cwd;
};

/**
 * Run the check a `right-release <args>` invocation owes, in this process. Returns null when the command is not guarded or the
 * check is green (nothing is printed then), else { exitCode: 1, lines } for the caller to print: the findings and why nothing
 * was started. A check that cannot run is red too.
 */
export function guardCommand({ args, cwd = process.cwd(), run = runAppCheck, source = null, verdict = guardVerdict } = {}) {
  const checkMode = checkModeFor(args);
  if (!checkMode) return null;
  const name = args[0].startsWith("-") ? "build" : checkedCommandOf(args) ?? args[0];
  // A source split (source-split.mjs): the process runs in the door's snapshot of `source.commit`, which has no git directory. The
  // rules read that commit from the checkout `source.repo`, whatever the command's usual mode (the snapshot IS the commit, so a
  // "worktree" command checks it as a commit; the checkout's own working tree is never what is built).
  const mode = source ? "commit" : checkMode;
  const dir = source ? source.repo : appDirectory(args, cwd);
  const repo = source ? source.repo : repoRoot(dir);
  if (!repo) return { exitCode: 1, lines: [`right-release ${name}: the app check needs a git repository and ${dir} is not inside one; nothing was started`] };
  const tier = tierForCommand(name, args);
  // In a split the rules read the gate's snapshot of the commit where it lies (`source.snapshot`: no export of every committed file to a temporary
  // folder), and a pass is kept for the commit's tree, the tier and the rule code (guard-verdict.mjs). The first command of a commit runs the rules once;
  // every later command, in this gate run or another, reads the kept pass. Outside a split nothing is kept: the tree on disk has no id to keep it under.
  const inSnapshot = Boolean(source && typeof source.snapshot === "string" && source.snapshot);
  const kept = inSnapshot ? verdict({ commonDir: source.commonDir, tree: source.tree, tier, refuse: BUILD_REFUSES }) : null;
  if (kept?.passed()) return null;
  const result = run({ repo, mode, ...(source ? { commit: source.commit } : {}), ...(inSnapshot ? { snapshot: source.snapshot } : {}), tier, label: "check", refuse: BUILD_REFUSES });
  if (result.exitCode === 0) { kept?.pass(); return null; }
  const why = result.exitCode === 2 ? "could not run" : "found problems";
  return { exitCode: 1, lines: [...result.lines, ...result.errLines, `right-release ${name}: the app check ${why} in ${repo}; nothing was started. Fix the above and commit, then run it again.`] };
}

// ---- command line ---------------------------------------------------------------------------------------------------------------

/**
 * `check [--repo <dir>] [--commit <rev> | --worktree] [--rule-tier compile|release] [--only <rule,...>] [--list] [--print-baseline] [--baseline <file>]`.
 * `--rule-tier` defaults to compile (see TIERS); `--list` prints every rule with its tier. (`--tier patch|update` is the upload tier, elsewhere.)
 * `--repo` defaults to the git top-level of `cwd` (or `defaultRepo`). Returns the exit code: 0 pass, 1 findings, 2 could not run.
 */
export async function main(argv, { out = (s) => process.stdout.write(`${s}\n`), err = (s) => process.stderr.write(`${s}\n`), label = "check", rules = RULES, defaultRepo = null, cwd = process.cwd(), central, now, snapshot = null } = {}) {
  const arg = (flag) => { const i = argv.indexOf(flag); return i >= 0 ? argv[i + 1] : undefined; };
  if (argv.includes("--list")) { for (const r of rules) out(`${r.id} (${r.gap}) ${tierOf(r)}`); return 0; }
  const tier = arg("--rule-tier") ?? "compile";
  const repo = arg("--repo") ? path.resolve(arg("--repo")) : defaultRepo ?? repoRoot(cwd);
  if (!repo) { err(`${label}: not inside a git repository (use --repo <dir>)`); return 2; }
  const result = runAppCheck({
    repo,
    mode: argv.includes("--worktree") ? "worktree" : "commit",
    commit: arg("--commit"),
    only: arg("--only")?.split(",").filter(Boolean) ?? null,
    baseline: arg("--baseline"),
    printBaseline: argv.includes("--print-baseline"),
    rules, tier, label, ...(central === undefined ? {} : { central }), ...(now ? { now } : {}), ...(snapshot ? { snapshot } : {}),
  });
  for (const line of result.lines) out(line);
  for (const line of result.errLines) err(line);
  return result.exitCode;
}

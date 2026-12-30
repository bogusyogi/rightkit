# Changelog

## 0.2.5

- `rightkit-lint web-logic`: refuses cryptography, network, browser storage, `navigator.clipboard`, and `Phase|Stage|Step|State|Status` state-machine unions/enums in the TypeScript folders an app declares under `webLogic`, outside the adapter files it names.

## 0.2.4

- `comments strip` writes nothing when any file of the run would change in code, and leaves a space where a comment held two tokens apart. Strict mode keeps the doc comments of a derive behind `cfg_attr`.
- `rightkit-lint duplicates [--root <dir>] [--workspace <dir>] [--crate-prefix <p>] [--transitive]` reports local Rust code that still copies an adopted `rightkit-*` crate. It reads files only and needs Python 3.11+.
- `comments` also counts Go, TOML, YAML and CSS when `ci/comment-baseline.json` lists their extensions in `extensions` (`go`, `toml`, `yml`, `yaml`, `css`); without the list the files counted are unchanged. `check --update` keeps the list. A `// rk-test:` marker and a `# noqa` line are comments a tool reads.
- `tools/lintscan.py <base-commit> <file>...` lists the clippy findings a removed comment can newly trigger in Rust files after `strip`.
- `rightkit-lint deadcode check [--root <dir>] [--baseline <file>]`: the knip and jscpd ratchet against `ci/deadcode-baseline.json`. The app keeps its baseline and lists `knip` and `jscpd` in its own devDependencies.
- Opt-in `"strict"` in `ci/comment-baseline.json` for `rightkit-lint comments`: also CSS, Java, `.cc`, `.cpp` and `.psm1`; Python docstrings and Python's own tokenizer; PowerShell's parser; TypeScript's parser when `strict.typescript` names a TypeScript 5 or 6 package folder; a narrower directive list; `generated/`, `dist/`, `target/`, `third_party/`, `.d.ts` and `.generated.*` left out. Without the key nothing changes.

## 0.2.3

- `rightkit-lint admission [--root <dir>] [--json]` (W1 blocker 1, decided by Adrian on 7 December 2026: "rightkit-ownership.json is the one admission source. A unit's manifest metadata is optional and, where present, is checked against it and never admits a unit on its own."; bogusyogi/rightkit#2099). Files only. It reports a unit without an ownership file, an ownership file whose `package` is not the manifest name, one with no capability or with a capability lacking `capability` or `summary`, and manifest metadata that names an admission or ownership key. Not yet wired into a gate: activation belongs to the release owner. At RightKit main it reports 2 findings, rightkit-roots (backfill pending #2114) and @rightkit/build-control-policy (#2122).

## 0.2.2

- `comments` uses git only when `git rev-parse --is-inside-work-tree` says the root is in a work tree; a stub `.git/` (the gate snapshot keeps one holding only `config`) now gets the `.gitignore` walk.

## 0.2.1

- `comments` works without `.git`: in a tree with no `.git` (a gate snapshot) it walks the files with the `.gitignore` rules, nested files included, and lists what `git ls-files` would. `verify` still reads HEAD through git.

## 0.2.0

- **`rightkit-lint comments <check|list|strip|verify|count>`** ports the no-comments ratchet into the package, as the union of the three copies that had drifted apart (`pulse/scripts/comments/comments.mjs`, `coderight/scripts/comments/comments.mjs`, Legion's `commands/comments` in Rust). `check` fails when a file has more comment lines than `ci/comment-baseline.json` allows; `check --update` only lowers numbers, never adds a file, and keeps `outside`. `list` prints JSON lines with a `required` field, `strip` deletes the comments no tool reads, `verify` proves the working files differ from HEAD by comments and layout only, `count` reports by language. Languages: Rust, Swift, Kotlin, JS/TS, C/ObjC, shell, PowerShell, Python. The baseline format is unchanged and stays readable by all three existing copies.
- **`rightkit-lint docs <check|report>`** adds a ratchet for agent-facing prose (`AGENTS.md`, `CLAUDE.md`, `AGENTS.override.md`, `**/SKILL.md`, `.cursor/rules/**`, `docs/agent-rules/**/*.md`, plus `include` globs) in `ci/text-baseline.json`: per-file and total byte budgets that only fall, dead backticked paths, and bullets duplicated across two source files (files in `generated` are skipped). `report` prints bytes, headroom and, when `<git-common-dir>/legion/reads.jsonl` exists, the prose files nobody read.
- Root is `--root <dir>`, default the current directory. New exports `@rightkit/lint/comments` and `@rightkit/lint/docs`; new `test` script.
- `verify` is stricter than the three copies: a removed comment that joined two tokens (`a/**/b` to `ab`) now counts as a code change.
- A baseline may carry `required` entries (`lang`, optional `path`, `test`, `why` as regular-expression sources) for comments a repository's own tools read, which replaces coderight's hard-coded `path` rules.

## 0.1.0

- **First release: the Rust rule set and its check (bogusyogi/rightkit#1847).** `rules/rust.toml` holds five rules as data: no lint waivers, no discarded errors, no crash calls in product code, no bare sleeps, no unsafe code outside declared FFI crates. Each rule carries the message it shows the agent. The set is the one Legion's engine compiles clean with (Legion `ba120090`, gate compile green on the Mac).
- **`rightkit-lint check`** finds every Cargo workspace among the repository's tracked files and checks its lint table, every member's opt-in, every `clippy.toml` clippy reads, and every tracked Rust file and manifest for waivers. `--tier release` refuses entries the app lists under `adopting`; `--tier compile` only reports them.
- **`rightkit-lint apply`** writes the missing lint entries, member opt-ins and `clippy.toml` settings. It never edits waivers.
- **`lib/waivers.mjs`** is the waiver scanner from `@rightkit/release` 0.6.91 (`lint-waivers.mjs`, rule G30), moved here unchanged so the rules and their scanner have one owner.

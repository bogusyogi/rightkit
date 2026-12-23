# @rightkit/lint

The RightKit lint rule set, and the check every app runs against it. The rules are data in `rules/rust.toml`; `rightkit-lint check` reports every place a repository falls short of them, and `rightkit-lint apply` writes the missing settings.

| Item | Value |
|---|---|
| Where it runs | Dev tooling and the app's check stage (Node, run from the repository root) |
| Rust pair | none: it reads `Cargo.toml` and `clippy.toml`, it does not compile |
| Version | see INDEX.md |
| License | MIT OR Apache-2.0 |

## The rules

Every Cargo workspace an app builds carries every entry. An app may be stricter, never looser.

| Rule | Settings |
|---|---|
| No lint waivers | clippy `allow_attributes = "deny"`, and no `#[allow]`, `#[expect]`, `cfg_attr` waiver, `"allow"` level or lint-disabling rustflag in tracked files |
| No discarded errors | rustc `unused_must_use`, clippy `let_underscore_must_use`, `let_underscore_future`, `unused_result_ok` |
| No crash calls in product code | clippy `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`, `dbg_macro`; tests are exempt through `clippy.toml` |
| No bare sleeps | clippy `disallowed_methods` with `std::thread::sleep` and `tokio::time::sleep` banned in `clippy.toml` |
| No direct file or environment calls | clippy `disallowed_methods` with the file owner's forms banned: `std::fs::rename`, `std::fs::copy`, `std::fs::remove_dir_all`, and the `tokio::fs` forms `rename`, `copy`, `remove_dir_all`; and the environment owner's forms banned: `std::env::var`, `var_os`, `vars`, `vars_os` and `std::env::home_dir` |
| No unsafe code | rustc `unsafe_code = "forbid"`, except in crates the app declares as FFI owners, which deny `unsafe_op_in_unsafe_fn` and clippy `undocumented_unsafe_blocks` |

`rules/rust.toml` also carries the message each rule shows the agent that trips it.

## Entry points

| Import | Contents |
|---|---|
| `@rightkit/lint` | `lib/rust.mjs`: `loadRules()`, `loadConfig(root)`, `discover(root, config)`, `check(root)`, `apply(root)` |
| `@rightkit/lint/waivers` | `lib/waivers.mjs`: `waiverKindOf(file)`, `waiversIn(text, kind)` |
| `@rightkit/lint/comments` | `lib/comments.mjs`: `commentsOf`, `analyse`, `stripText`, `codeOnly`, `check`, `list`, `strip`, `verify`, `count`, `runComments` |
| `@rightkit/lint/docs` | `lib/docs.mjs`: `proseFiles`, `deadRefs`, `duplicateBullets`, `check`, `report`, `runDocs` |
| `rightkit-lint` (bin) | `check [--root <dir>] [--tier compile\|release] [--json]`, `apply [--root <dir>]`, `rules`, `comments <check\|list\|strip\|verify\|count>`, `docs <check\|report>`, `admission [--root <dir>] [--json]`, `duplicates [--root <dir>] [--workspace <dir>] [--crate-prefix <p>] [--transitive]` |

`admission` checks every crate (`crates/*`) and npm package (`packages/*`) against its `rightkit-ownership.json`, the one admission source (Adrian, 7 December 2026): the file must exist, name the manifest's package and list at least one capability with a summary. Manifest `rightkit` metadata is optional; where present it may not carry an admission or ownership key, and it never admits a unit on its own. Files only; it exits 1 on any finding. `packages/release` declares itself in `ownership-declaration.json`, because its `rightkit-ownership.json` is the generated catalog.

`check` finds every Cargo workspace among the repository's tracked files (git), plus any crate that no workspace lists, and checks:

- the workspace lint table carries every entry at least as strict as the rule;
- every member crate has `[lints] workspace = true`, or is a declared owner or FFI crate with its own complete table;
- every `clippy.toml` clippy reads for a member carries every key and banned method (a crate's own `clippy.toml` replaces the root one, so it must be complete too);
- no tracked Rust file or manifest holds a waiver.

Bin exit codes: `0` when nothing is refused, `1` when something is, `2` on an unreadable file, `64` on usage errors.

`apply` writes missing lint entries, raises looser levels, adds `[lints] workspace = true` to members and fills `clippy.toml`. It never edits waivers: those are fixed in code. It prints what it could not write as `by hand:` lines.

## App configuration

`rightkit-lint.json` at the repository root, or `"rightkitLint"` in `package.json`. Every key is optional.

```json
{
  "workspaces": ["engine"],
  "owners": { "engine/crates/legion-wait": ["disallowed_methods"] },
  "ffi": ["rightkit-mesh-ffi"],
  "adopting": ["unwrap_used"]
}
```

| Key | Meaning |
|---|---|
| `workspaces` | Workspace roots to check. Without it, every tracked `Cargo.toml` is considered |
| `owners` | A crate that owns a banned call keeps its own table and may drop the entries listed for it, and only those |
| `ffi` | Crates allowed unsafe code, under the FFI entries |
| `adopting` | Entries the app is still cleaning up: reported at `--tier compile` without refusing, refused at `--tier release` |

An app that is not clean can compile and test the cleanup, but cannot qualify or release.

## comments: the no-comments ratchet

```sh
pnpm exec rightkit-lint comments check [--update] [--root <dir>]
pnpm exec rightkit-lint comments list <path>...
pnpm exec rightkit-lint comments strip <path>...
pnpm exec rightkit-lint comments verify [<path>...]
pnpm exec rightkit-lint comments count
```

Code carries no comments. The ratchet counts comment lines in tracked Rust, Swift, Kotlin, JS and TS, C and Objective-C, shell, PowerShell and Python files, and fails when a file has more than `ci/comment-baseline.json` allows. Go, TOML, YAML and CSS are counted when the baseline lists their extensions, for example `"extensions": ["go", "toml", "yml", "yaml", "css"]`. After `strip` on Rust files, `python node_modules/@rightkit/lint/tools/lintscan.py <commit before the strip> <files>` lists the clippy findings the removal can newly trigger.

| Command | Does |
|---|---|
| `check` | Fails (exit 1) when any file has more comment lines than its baseline number, or has no number. Without `ci/comment-baseline.json` it fails and asks for `--update` |
| `check --update` | Writes the baseline at today's counts. The first run on a repository with no baseline adopts it. Afterwards it only lowers numbers and drops files that fell to zero or were deleted; if any file has more than its number, or is not listed, it writes nothing and exits 1 |
| `list <path>...` | One JSON object per comment group: `id` (`file:line`), `lines`, `ownLine`, `required` (the reason a tool reads it, or `null`), `text`, `next` (the next code line). No path means every tracked file |
| `strip <path>...` | Deletes every comment under the paths that no tool reads, drops the line when nothing else is on it, trims trailing spaces and collapses the blank lines it leaves. CRLF files stay CRLF. A space stays where the comment held two tokens apart. It writes nothing when a span is not a comment or any file's code would change. It needs at least one path and never runs on the whole repository |
| `verify [<path>...]` | Compares the working files with `HEAD` after removing comments and layout. Prints `<n> changed file(s), <n> with a change that is not a comment or layout` and exits 1 when any file changed in code |
| `count` | Comment lines left, by language, then the total |

Comments a tool reads are never counted and never deleted: a `SAFETY` line and a `# Safety` section (clippy), `swift-tools-version` and `swiftlint:` (Swift), `ktlint-` and `noinspection` (Kotlin), `/// <reference`, `@ts-*`, `eslint-`, `oxlint-`, `prettier-ignore`, `biome-ignore`, `@vite-ignore`, `webpack*`, `@jsxImportSource`, `c8 ignore`, `istanbul ignore` and JSDoc blocks with `@type`, `@typedef`, `@param`, `@returns`, `@template`, `@satisfies` or `@import` (JS and TS), `shellcheck` and `#requires` (shell and PowerShell), `NS_ASSUME` and `clang-format on|off` (C), and a Rust doc comment on a clap `Parser`, `Subcommand`, `Args` or `ValueEnum` item (clap prints it as `--help`). Rust attributes such as `#[allow(clippy::...)]` are code, not comments, and are never touched.

`vendor/`, `Vendor/`, `third_party/` and `node_modules/` are always outside. The baseline can add more.

`ci/comment-baseline.json`:

```json
{
 "rule": "no comments in code; a number here may only fall",
 "total": 3,
 "files": { "src/a.rs": 3 },
 "outside": ["(^|/)fixtures/"],
 "required": [{ "lang": "rust", "path": "^crates/mobile/", "test": "^//[/!]", "why": "the crate denies missing_docs" }]
}
```

`outside` and `required` are optional. `outside` entries are regular-expression sources tested against the path. A `required` entry names a language (`rust`, `swift`, `kotlin`, `js`, `c`, `hash`), an optional path pattern and a pattern tested against the comment text. `check --update` keeps both. The file format is the one the Pulse, CodeRight and Legion copies write. Legion's Rust copy reads `outside` and keeps it on `--update`; the two JS copies ignore it, and no older copy reads `required`.

Limit: `strip` and `verify` share one lexer. A comment the lexer mistakes for code survives, and code it mistakes for a comment is removed in the before text and the after text alike, so `verify` proves that a strip changed nothing the lexer reads as code, not that the lexer is right. Read the diff of a strip on syntax the tests do not cover (JS regex literals after `)` or `}`, shell `case` patterns, Python f-string nesting).

## docs: the agent-prose ratchet

```sh
pnpm exec rightkit-lint docs check [--update] [--root <dir>]
pnpm exec rightkit-lint docs report [--root <dir>]
```

Agent-facing prose is read on every session, so it has a byte budget. The files in scope are `AGENTS.md`, `CLAUDE.md`, `AGENTS.override.md`, every `SKILL.md`, `.cursor/rules/**`, `docs/agent-rules/**/*.md`, and any glob in `include` (the listing is tracked files plus untracked files git does not ignore).

`check` fails (exit 1) on any of:

- **Budget.** A file larger than its number in `ci/text-baseline.json`, a file with no number, or a total above `total`. A repository with no baseline fails and asks for `--update`.
- **Dead reference.** A backticked path in one of those files that does not exist. A candidate contains a `/` or ends in a known extension (`md`, `mjs`, `ts`, `json`, `toml`, `rs`, `py`, `sh` and similar). It resolves against the root, then the file's own folder; a name with no `/` also resolves when any listed file has that name. Not references: fenced code blocks, URLs, `a::b` paths, `@scope/pkg`, anything with a space, glob or placeholder character, a lone `word/word` whose first folder does not exist (`and/or`), and a bare `Name.js` (`Node.js`).
- **Duplicate bullet.** The same `- ` bullet (lower-cased, whitespace collapsed, at least 20 characters, outside fenced code) in two different files. Files listed in `generated` are not compared, so a generated file and its source do not collide.

`check --update` writes the baseline. The first run adopts it at today's sizes. Afterwards it only lowers numbers and drops deleted files; a file over its number, an unlisted file or a total over `total` writes nothing and exits 1. It then runs the dead-reference and duplicate checks and exits 1 if either finds something.

`report` prints JSON: `files` (`path`, `bytes`, `budget`, `headroom`, `generated`), `total`, `budget` (`total`, `headroom`, or `null` without a baseline) and `reads`. When `<git-common-dir>/legion/reads.jsonl` exists (one JSON object per line with a `path`), `reads.zeroReads` lists the prose files nobody read; otherwise `reads` is `null`.

`ci/text-baseline.json`:

```json
{
 "rule": "agent-facing prose has a byte budget; a number here may only fall",
 "total": 18400,
 "files": { "AGENTS.md": 9200, "docs/agent-rules/workspace.md": 9200 },
 "include": ["docs/playbooks/*.md"],
 "generated": ["AGENTS.md"],
 "ignoreRefs": ["^dist/"]
}
```

`include`, `generated` (paths or globs) and `ignoreRefs` (regular-expression sources for reference text to skip) are optional and kept by `--update`.

## comments: strict mode

`"strict": true` or `"strict": { "typescript": "<TypeScript 5 or 6 package folder, relative to the root>" }` in `ci/comment-baseline.json`. It also reads CSS, Java, `.cc`, `.cpp` and `.psm1`; counts Python docstrings (needs `py -3.11` on Windows, `python3` elsewhere); reads PowerShell with its parser when it is installed; keeps only the Rust, Swift, Kotlin, TypeScript/Vite/Biome, Python and `#Requires` directives; and leaves `generated/`, `dist/`, `target/`, `vendor/`, `third_party/`, `.d.ts` and `.generated.*` out. Without `typescript`, JS and TS use the built-in lexer. `check --update` keeps the key. Without `strict` nothing changes.

## deadcode: the knip and jscpd ratchet

`rightkit-lint deadcode check [--root <dir>] [--baseline <file>]` runs `pnpm exec knip` and `pnpm exec jscpd` in the root and fails when any knip category, the jscpd clone count or the duplication percentage is above the baseline (default `ci/deadcode-baseline.json`: `{ "knip": { <every category>: n }, "jscpd": { "clones": n, "percentage": n } }`). The app lists `knip` and `jscpd` in its own devDependencies.

## Tests

From `packages/lint`: `node --test test/comments.test.mjs test/docs.test.mjs test/cli.test.mjs` (the package `test` script). The tests build throwaway git repositories under the system temp directory.

## Example

```sh
pnpm exec rightkit-lint check
pnpm exec rightkit-lint check --tier release --json
pnpm exec rightkit-lint apply
```

## Known issues

- `check` and `apply` are Rust only. TypeScript, Swift and Python lint rules are not in the set yet; `comments` covers those languages.
- `apply` adds a banned method to an existing `disallowed-methods` array by inserting a line after its opening bracket. An array written on one line stays valid TOML but is left untidy; reformat it by hand.
- Nothing yet stops an app from moving an entry back into `adopting`.

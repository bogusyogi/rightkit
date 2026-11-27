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
| `rightkit-lint` (bin) | `check [--root <dir>] [--tier compile\|release] [--json]`, `apply [--root <dir>]`, `rules` |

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

## Example

```sh
pnpm exec rightkit-lint check
pnpm exec rightkit-lint check --tier release --json
pnpm exec rightkit-lint apply
```

## Known issues

- Rust only. TypeScript, Swift and Python rules are not in the set yet.
- `apply` adds a banned method to an existing `disallowed-methods` array by inserting a line after its opening bracket. An array written on one line stays valid TOML but is left untidy; reformat it by hand.
- Nothing yet stops an app from moving an entry back into `adopting`.

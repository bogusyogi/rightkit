# Changelog

## 0.5.0

- Breaking: needs `rightkit-context-runtime` 0.4, whose types this crate re-exports.
- Breaking for dependents: needs `rightkit-repo-graph` 0.7 and `rightkit-context-runtime` 0.4, and types of at least one of them are in the public API.

## 0.4.0

- Breaking for dependents: needs `rightkit-context-protocol` 0.4, `rightkit-repo-graph` 0.6, `rightkit-context-client` 0.3, `rightkit-context-runtime` 0.3, and types of at least one of them are in the public API.

## 0.3.0

- New for a host that ships its own program: `host_cli` (the command tree with operator-only commands refused; the host passes the help text that names it) and `dispatch::run_host`. Not compiled.
- Requires `rightkit-child-process` 0.5.20: an older version has no `run_git_read` and the build failed against it. Not compiled.
- Security: the commit check could start a program the repository's git config names. Its git reads now start none. Not compiled.
- `memory review list`, `due`, `decide` and `prepare` run the store's `review-*` commands. Before, every one failed with `unsupported command`.
- `ledger search` searches only the current repository, so sections of other repositories no longer crowd its matches out of the result.
- A session with a named memory caller runs only `memory push`, `search`, `get`, `list` and `scopes`; a malformed caller runs nothing; `hook`, `blueprint hook` and `receipts confirm` are refused with exit 0. The rule is `dispatch::caller_refusal`, for a host with its own dispatch. Before, such a session could delete, erase, put and export memories.
- Every program that opens the graph folder moves to `rightkit-repo-graph` 0.5.0 in the same release; each stored graph is rebuilt once.
- `blueprint` gains `check` and `hook` (module `blueprint_hook`); `status` carries the hook measures and sensors; a write refused because the resident holds the store is sent to the resident.
- `memory push`, `search` and `delete` carry the named caller and its scope; `push --owner-key-file` stores as the owner; `delete --purge` removes the copies made from a memory. **Breaking:** `PushArgs` and `DeleteArgs` have new fields.
- New for a host command line: `memory_purge`, `memory_review`, `operator_only`, `adapt_preferences`, `adapt_mine` and their argument types; `modes::HostText` with `install_host` carries the host's wording, version and enrollment rules.
- Breaking: `cli::Command` has a `Ledger` variant (`ledger register|search|outline|read`, module `ledger_commands`; the host passes the enrolled roots).
- `blueprint` gains `commit-check` (module `commit_check`) and `unenroll`, splits and checks `--max-bytes=` and `--deadline-ms=`, drops `--json`, waits as long as the query's own limit, repeats a `build` or `refresh` while it saves progress, says what to do about `deadline_exceeded` and `blueprint_oversized`, and leaves `federate`'s own `--repo` alone. The word handling is module `blueprint_args`.
- Breaking: `push compress` and `context resolve` are commands; `modes::context_resolve_with` takes the state root and the enrolled bindings.
- `modes::ask_at`, `record_pull_receipt_at` and `memory_provenance_key` are public for a host command line.
- A store written by a newer release exits 3 (`dispatch::store_newer_is_not_available`).
- `history search` takes `--kind`; `modes::history_with_off_hint` takes the host's own hint.
- `init` refuses a scope with padding or control characters and validates one with spaces. `native_init::unenroll` removes a binding. `native_init::init_with` takes `InitRules`.
- `receipts_mark_at`, `receipts_confirm_at` and `receipts_list_at` take the state root. `hook_files` and the helpers of `modes` a host command line shares are public.

## 0.2.3

- `memory push` reads the admission answer of `rightkit-context-runtime` 0.2.0: the write is accepted when it reports the requested scope, `outside` provenance and a `requestId`, and no longer expects the id `<scope>/<name>`. `--json` adds `provenance`, `requestId`, `sourceRecordId` and `status`.

## 0.2.2

- Enrolling or rebinding a repository (`native_init::init`) builds the proposed account registry under the registry lock and refuses, writing nothing, when that registry would leave a profile registry binding without its account counterpart (for example a rebind of a root both registries bind), with the runtime's `profile_registry_orphaned` detail. It calls `rightkit_context_runtime::authorization::refuse_orphaning_registry_write`, so the writer and the reader apply one rule. It no longer refuses on the existing state before the write, so an enrollment that repairs an orphan is accepted. The `rightkit-context-runtime` requirement is now 0.1.9, the first release that carries that check.
- `history` sets the new `kind` field of the runtime's history query to `None`; behavior is unchanged.

## 0.2.1

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.0 requires 0.4.9. The 0.2.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-context-client` 0.1 -> 0.2, `rightkit-context-protocol` 0.1 -> 0.2, `rightkit-crash` 0.3 -> 0.4, `rightkit-memory-core` 0.1 -> 0.2. 0.1.0 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.0 in place (#1572). No source change in this crate since 0.1.0.

## Unreleased

- Added: `history pilot --tasks <file> --json` prints the transcript pilot report (`membrane.history.pilot.v1`).
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `membrane` (engine).

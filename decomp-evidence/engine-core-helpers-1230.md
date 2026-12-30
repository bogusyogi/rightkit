# engine-core helper moves: check evidence

Branch `decomp/engine-core-helpers-1230`. Build evidence is for commit `d84a4464df`. Delete this file before the merge.

Gate 0.6.38 built from rustright `b4b51e87d0a5`, Linux x86_64, rustc 1.100.1, Node 26.15.0.

| Check | Result |
|---|---|
| `gate preflight`, three crates | pass (run as part of the build below) |
| `gate build`, three crates | fail: blocked in `rightkit-agent-tools-fs-exec`, outside this cut |
| Type-check and lint of the three crates | not run (their dependency does not compile) |
| Tests of the three crates | not run |

## Lines in src/

| Crate | Now | At f226ac2963 |
|---|---|---|
| rightkit-agent-engine-core | 20315 | 22433 |
| rightkit-agent-compaction | 12578 | 11982 |
| rightkit-agent-turn-recovery | 16827 | 15296 |

engine-core is still over 20,000. `.gate-ratchet.json` is unchanged.

## Command

```
gate build . --workspace rightkit-agent-compaction --workspace rightkit-agent-turn-recovery --workspace rightkit-agent-engine-core
```

## Errors (engine-core build, all 39)

```
crates/rightkit-agent-tools-fs-exec/src/edited_format.rs:69:49 | error[E0433]: cannot find module or crate `futures` in this scope
crates/rightkit-agent-tools-fs-exec/src/shell/implementation/change_diff.rs:158:33 | error[E0433]: cannot find `search` in the crate root
crates/rightkit-agent-tools-fs-exec/src/edit_file.rs:31:34 | error[E0425]: cannot find function `resolve_for` in module `crate::read_file`
crates/rightkit-agent-tools-fs-exec/src/edit_file.rs:122:35 | error[E0425]: cannot find function `resolve_for` in module `crate::read_file`
crates/rightkit-agent-tools-fs-exec/src/edit_file.rs:376:31 | error[E0425]: cannot find function `resolve_for` in module `crate::read_file`
crates/rightkit-agent-tools-fs-exec/src/shell/implementation/tools.rs:381:13 | error[E0425]: cannot find function `execute_shell_git_guarded` in this scope
crates/rightkit-agent-tools-fs-exec/src/shell/implementation/tools.rs:872:32 | error[E0425]: cannot find function `name_stored_outputs` in this scope
crates/rightkit-agent-tools-fs-exec/src/shell/implementation/tools.rs:1049:28 | error[E0425]: cannot find function `stored_output_dir` in this scope
crates/rightkit-agent-tools-fs-exec/src/shell/implementation/tools.rs:1182:13 | error[E0425]: cannot find function `shield_git` in this scope
crates/rightkit-agent-tools-fs-exec/src/shell/implementation/git_protect.rs:375:22 | error[E0425]: cannot find function `execute_shell_recorded` in this scope
crates/rightkit-agent-tools-fs-exec/src/undo_edit.rs:50:37 | error[E0425]: cannot find function `resolve_for` in module `crate::read_file`
crates/rightkit-agent-tools-fs-exec/src/write_file.rs:51:35 | error[E0425]: cannot find function `resolve_for` in module `crate::read_file`
crates/rightkit-agent-tools-fs-exec/src/write_file.rs:68:37 | error[E0425]: cannot find function `resolve_for` in module `crate::read_file`
crates/rightkit-agent-tools-fs-exec/src/write_file.rs:224:31 | error[E0425]: cannot find function `resolve_for` in module `crate::read_file`
crates/rightkit-agent-tools-fs-exec/src/output_diagnostics.rs:9:32 | error[E0603]: function `apply_command_rule` is private
crates/rightkit-agent-tools-fs-exec/src/output_diagnostics.rs:9:52 | error[E0603]: function `progress_noise` is private
crates/rightkit-agent-tools-fs-exec/src/output_diagnostics.rs:9:68 | error[E0603]: function `rewrites_output` is private
crates/rightkit-agent-tools-fs-exec/src/line_edit.rs:351:30 | error[E0603]: struct `LineMove` is private
crates/rightkit-agent-tools-fs-exec/src/secret_env.rs:46:34 | error[E0603]: function `holds_known_credential` is private
crates/rightkit-agent-tools-fs-exec/src/shell/implementation/execution_helpers.rs:2387:43 | error[E0603]: module `git_shield` is private
crates/rightkit-agent-tools-fs-exec/src/shell/implementation/execution_helpers.rs:2462:46 | error[E0603]: constant `LINUX_TEMPORARY_FOLDER` is private
crates/rightkit-agent-tools-fs-exec/src/shell/implementation/git_protect.rs:378:45 | error[E0603]: module `git_shield` is private
crates/rightkit-agent-tools-fs-exec/src/line_edit.rs:266:18 | error[E0624]: method `moved_lines` is private
crates/rightkit-agent-tools-fs-exec/src/line_edit.rs:274:14 | error[E0624]: method `record_seen_lines` is private
crates/rightkit-agent-tools-fs-exec/src/line_edit.rs:292:14 | error[E0624]: method `has_seen_lines` is private
crates/rightkit-agent-tools-fs-exec/src/line_edit.rs:336:14 | error[E0624]: method `write_line_edit` is private
crates/rightkit-agent-tools-fs-exec/src/line_edit.rs:349:22 | error[E0624]: method `note_line_move` is private
crates/rightkit-agent-tools-fs-exec/src/line_edit.rs:185:22 | error[E0624]: method `record_seen_lines` is private
crates/rightkit-agent-tools-fs-exec/src/read_file/implementation/tool_and_rich_readers.rs:211:19 | error[E0425]: cannot find function `resolve_for` in this scope
crates/rightkit-agent-tools-fs-exec/src/read_file/implementation/tool_and_rich_readers.rs:330:26 | error[E0624]: method `record_seen_lines` is private
crates/rightkit-agent-tools-fs-exec/src/shell/implementation/execution_helpers.rs:2387:66 | error[E0624]: associated function `for_workspace` is private
crates/rightkit-agent-tools-fs-exec/src/shell/implementation/execution_helpers.rs:2388:16 | error[E0624]: method `install` is private
crates/rightkit-agent-tools-fs-exec/src/undo_edit.rs:49:13 | error[E0277]: the size for values of type `[u8]` cannot be known at compilation time
crates/rightkit-agent-tools-fs-exec/src/undo_edit.rs:52:20 | error[E0277]: the size for values of type `[u8]` cannot be known at compilation time
crates/rightkit-agent-tools-fs-exec/src/undo_edit.rs:182:31 | error[E0599]: no method named `clone` found for struct `std::path::Path` in the current scope
crates/rightkit-agent-tools-fs-exec/src/write_file.rs:67:13 | error[E0277]: the size for values of type `[u8]` cannot be known at compilation time
crates/rightkit-agent-tools-fs-exec/src/write_file.rs:70:20 | error[E0277]: the size for values of type `[u8]` cannot be known at compilation time
crates/rightkit-agent-tools-fs-exec/src/write_file.rs:141:23 | error[E0599]: no method named `clone` found for struct `std::path::Path` in the current scope
crates/rightkit-agent-tools-fs-exec/src/write_file.rs:189:32 | error[E0599]: no method named `clone` found for struct `std::path::Path` in the current scope
```

## Earlier blockers, now cleared

`rightkit-agent-llm-providers` and `rightkit-agent-tool-spi` failed at 27a275b977; fixed on the base by d2d287865.

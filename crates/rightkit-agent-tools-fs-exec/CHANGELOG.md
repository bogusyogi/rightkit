# Changelog

## 0.1.1

- The file tools (`read_file`, `apply_patch`, `edit_file`, `line_edit`, `multi_edit`, `undo_edit`, `write_file`, `edit_helpers`, `rich_parser_worker`, `edited_format`) moved to `rightkit-agent-tools-fs` and are re-exported here.

- New modules `line_edit`, `edited_format`, `output_diagnostics`, `secret_env`, `command_leftovers`, `linux_reads`, `rust_build_grants` and `file_stamp`.
- The shell puts a repository's hooks and config back after a command that changed them (`git_protect`) and notes secrets a command printed. Bypass mode is not guarded.
- Carried from CodeRight's harness comparison (branch `ooga` of bogusyogi/coderight). Not compiled.

## 0.1.0

- First release: split out of `rightkit-agent-coding-tools`.

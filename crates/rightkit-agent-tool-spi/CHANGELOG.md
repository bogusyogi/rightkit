# Changelog

## 0.1.1

- New modules `harness_options`, `syntax` (tree-sitter grammars for Go, JavaScript, Python, Rust and TypeScript) and `test_change_flag`.
- `path_access` gains `version_tag` and `read_advice`. The file service carries the lines a session has seen across its own edits.
- Sandbox: `git_shield` withholds a repository's hooks and config from a confined command.
- For the tool crates, now public and hidden from docs: `resolve_for`, `in_git`, `release_session_ledger`, the line-edit methods of the file service, `LineMove`, four `output_compaction` checks, `git_shield` and `LINUX_TEMPORARY_FOLDER`; `test_switches` also builds with `test-support`.
- Carried from CodeRight's harness comparison (branch `ooga` of bogusyogi/coderight). Not compiled.

## 0.1.0

- First release: split out of `rightkit-agent-coding-tools`.

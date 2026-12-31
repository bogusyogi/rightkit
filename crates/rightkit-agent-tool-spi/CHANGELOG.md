# Changelog

## 0.2.1

- A write, move, copy or removal happens in the folder its path was checked in, held by handle, or is refused. A folder that becomes a link in between no longer moves it elsewhere.
- `Tool::returns_foreign_content`: the answer is written by code installed from someone else.

## 0.2.0

- The file lifecycle tool and parser-backed annotations moved to `rightkit-agent-tools-fs`. Tool implementers no longer depend on the source parsers. Use `rightkit-agent-coding-tools` for the assembled tool API.

## 0.1.1

- New modules `harness_options`, `syntax` (now the `rightkit-agent-syntax` crate, re-exported) and `test_change_flag`.
- `path_access` gains `version_tag` and `read_advice`. The file service carries the lines a session has seen across its own edits.
- Sandbox: `git_shield` withholds a repository's hooks and config from a confined command.
- For the tool crates, now public and hidden from docs: `resolve_for`, `in_git`, `release_session_ledger`, the line-edit methods of the file service, `LineMove`, four `output_compaction` checks, `git_shield` and `LINUX_TEMPORARY_FOLDER`; `test_switches` also builds with `test-support`.
- Carried from CodeRight's harness comparison.

## 0.1.0

- First release: split out of `rightkit-agent-coding-tools`.

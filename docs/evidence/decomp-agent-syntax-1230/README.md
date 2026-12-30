# decomp/agent-syntax-1230: Gate evidence

Commit built: `26b093cb5a9cc4bd7b6ef91e871870d7dcbf66ed` (includes base commit `d2d287865`).
Linux cloud container, `gate` 0.6.38 from its published release, 30 December 2026.
Delete this folder before the branch is merged.

| Check | Result |
|---|---|
| `node scripts/preflight.mjs` | pass, 27 rules |
| `rightkit-agent-syntax` build, lint, test | pass, 1 test (`syntax-gate-build.txt`, `syntax-test.txt`) |
| `rightkit-agent-tool-spi` | fail at lint/compile (`three-crates-gate-build.txt`) |
| `rightkit-agent-tools-vcs` | fail: its dependencies `tool-spi` and `tools-fs-exec` do not compile |
| Tests of those two crates | not run |
| Windows, macOS | not run |

`compile-errors.txt` lists the errors. None is in a file this branch changed; all are in
`rightkit-agent-tool-spi`, `rightkit-agent-tools-fs-exec` or `rightkit-pdf-core`. Branch
`decomp/agent-tools-fs-1230` (at `81beea5f8`) is changing some of the same files; it was not
built here, so which errors it clears is unknown.

## Left for the file-tools merge

- Remove `rightkit-agent-syntax` from `rightkit-agent-tool-spi/Cargo.toml` once `test_change_flag.rs` moves.
- Remove the hidden `syntax` alias in `rightkit-agent-tool-spi/src/lib.rs`, and `syntax` from the
  re-export lists in `rightkit-agent-coding-tools/src/lib.rs` and `rightkit-agent-tools-fs-exec/src/lib.rs`
  (the latter is unused today).
- `rightkit-agent-tool-spi` still gets `tree-sitter` through `rightkit-agent-policy`.

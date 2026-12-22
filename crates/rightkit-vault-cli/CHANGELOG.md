# Changelog

## 0.2.0

- **Breaking:** `owner::EngineError` has the field `exit_code`.
- New `inject`: the whole template flow, from the bounded read to the owner-only write. An existing output is refused before the owner is asked.
- New `read_text`: a bounded UTF-8 read.

## 0.1.1

- A profile may not set more names that load code or move a program's own configuration, such as `HOME`, `GIT_DIR`, `CARGO_HOME`, `GOFLAGS`, `R_PROFILE_USER` and `COMPLUS_*`.

## 0.1.0

- First release: secret references, `.env` profiles, template planning and rendering, owner-approved requests with polling and cancel, owner-approved runs with secrets in the child environment only, owner-only file writes, and bash, zsh, fish and PowerShell completions.

# Changelog

## 0.2.2
- Added agent CLI grant subcommands and signed request support over `rightkit-vault-agent` 0.3.0 and `rightkit-password-vault` 0.4.0.

## 0.2.1
- Security: an inject to a file names its absolute path and whether it is overwritten in the owner request (`owner::ask_to_write`), writes that path only, never through a symbolic link, and refuses what is not a regular file. `write_private` with `overwrite` replaces the file instead of truncating it. Needs an engine that answers `names_target`. Not compiled. (audit 021-1)

- With `client`: `run_cli` is the whole command program. The app passes its names, commands, engine, suite and waiting message.
- `owner::read_one` asks for one field, and `owner::pause` is the wait a command program passes.
- `run::run_profile` loads a profile, then connects and runs, and returns the exit code as a byte. `run_failure` maps its errors.
- New feature `client`: the vault command-line grammar (`parse`, with the scheme and words passed in) and `ask`, which runs one call through the broker client of `rightkit-password-vault` and maps each owner outcome to its status and code. Off by default.

## 0.2.0

- **Breaking:** `owner::EngineError` has the field `exit_code`.
- New `inject`: the whole template flow, from the bounded read to the owner-only write. An existing output is refused before the owner is asked.
- New `read_text`: a bounded UTF-8 read.

## 0.1.1

- A profile may not set more names that load code or move a program's own configuration, such as `HOME`, `GIT_DIR`, `CARGO_HOME`, `GOFLAGS`, `R_PROFILE_USER` and `COMPLUS_*`.

## 0.1.0

- First release: secret references, `.env` profiles, template planning and rendering, owner-approved requests with polling and cancel, owner-approved runs with secrets in the child environment only, owner-only file writes, and bash, zsh, fish and PowerShell completions.

# minimal: the smallest standard application

A private repository with one Rust workspace: a library and a program, no
dependencies outside the repository.

What is written by hand for the build: `rightkit.json` (17 lines of content),
and the release profile in `Cargo.toml`. What is generated and committed, never
edited: `gate.json` and `rust-toolchain.toml` (`rightkit sync`). A private
repository has no CI workflow.

| Command | What runs |
| --- | --- |
| `rightkit check` | Class A: the standard check, `cargo fmt --check`, the lock check |
| `rightkit compile` | Class A, then one job: test compile (linted in the same pass), build, then the tests |
| `rightkit package` | the same, to the package stage; the program is stored by the gate with its SHA-256 |
| `rightkit release` | package, verify, publish to the folder `RIGHTKIT_PUBLISH_ROOT` names |

This application was taken through the real gate while this pack was written;
the transcript is in `evidence/`.

# Storage workflow cut: check evidence

Branch `decomp/storage-workflow-1230`, cut from `f226ac2963`. The checks ran on `db0d82b511f43c31cabf65ba77b44540cc31a4e0` on Linux
x86_64, Rust 1.100.1. The commit that adds this folder changes no code.

`gate` 0.6.38 was built from RustRight `b4b51e87d0a541132c51ec1d7b1ce42fa8a1273a` (the revision CI pins), not from a published release.

```
gate build . --workspace rightkit-agent-engine-storage-workflow --workspace rightkit-agent-engine-storage
```

Exit code 0.

| Check | Result | Evidence |
|---|---|---|
| `gate build`: preflight (incl. `standard`), compile | pass | `gate-build.log` |
| `rightkit-agent-engine-storage` tests | pass: 212 + 1 | `test-storage.log` |
| `rightkit-agent-engine-storage-workflow` tests | pass: 17 | `test-storage-workflow.log` |
| Dependent crates (engine, engine-api-workflows, learning, agent-server) | not run | |
| Storage crate without the `workflow` feature | not run | |
| Windows, macOS | not run | |

| Crate | Rust lines in `src/` |
|---|---|
| `rightkit-agent-engine-storage` | 15,975 (was 21,301) |
| `rightkit-agent-engine-storage-workflow` | 5,345 |

Differences from the agreed shape:

- The workflow tests are unit tests of the new crate, not integration tests of the storage crate. Moving them out left git unable to see
  `workflow.rs` as renamed, so preflight G30 counted its two lint waivers as new. They use the storage crate through a path-only
  dev-dependency, which Cargo drops on publish.
- `StorageError` lives in the new crate and the storage crate re-exports it, so the storage crate always depends on the new crate.

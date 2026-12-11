# Master specification

## 1. The shape

```
 application repository                    machine (Dell, Mac, CI runner, private builder)
 ----------------------                    -----------------------------------------------
 rightkit.json   (written by hand)         gate            RustRight, unchanged
 gate.json       (generated)        --->   gate-standard   RustRight's app standard check
 rust-toolchain.toml (generated)           rightkit        this design
 .github/workflows/gate.yml (generated,    rightkit-sign   sealed signer (only where releases are signed)
                  public only)             floor.json      pins rightkit + gate-standard as the standard check
 Cargo.toml, Cargo.lock, sources
```

An application writes one file. RightKit turns it into the files the gate
reads. The gate does all the work. RightKit then releases what the gate stored.

## 2. Components

There are two programs and five internal parts. Each part has one job and its
own tests. Nothing else exists.

### 2.1 `policy` (the shared settings)

- **Why it exists.** Common settings must live in one place that no application copies.
- **Owns.** What the generator writes: the Rust release and components, the gate commit CI builds, the Go release, the pinned actions, the workflow's name, default CI systems and runners, the sealed signer's path and digest per system.
- **Does not own.** The rules. `gate-standard` judges applications. If policy and the standard disagree, Class A fails loudly. Before a RightKit release, `gate-standard` built from the pinned commit is run over the reference applications (the real-gate test does it for `apps/minimal`; `evidence/standard-check.txt` is the run over both), so the disagreement is caught first.
- **Interface.** `policy.json`, embedded in the program. `policy.Default()`.
- **Configuration.** None at run time. A change is a RightKit release.
- **Tested by.** Every generator test, and that run of the standard check.

### 2.2 `spec` (`rightkit.json`)

- **Why.** An application needs one place to say what is specific to itself.
- **Owns.** The file's schema and structural validation; every problem reported at once.
- **Does not own.** Any rule of the app standard. It refuses only what the generator cannot turn into a step list (no `reads`, the whole repository as `reads`, an unknown key, CI on a private repository).
- **Interface.** `schemas/rightkit.schema.json`; `docs/INTERFACES.md` section 1.
- **Tested by.** `internal/spec/spec_test.go`: one positive, seventeen negatives, each with its reason.

### 2.3 `generate` (the generator and the drift check)

- **Why.** Shared build logic must not be copied into applications by hand, and what is generated must not drift.
- **Owns.** `gate.json`, `rust-toolchain.toml`, the workflow. A pure function of `rightkit.json` and policy: no clock, no machine setting, no other file. `Check` compares the committed files to its own output, byte for byte, ignoring line endings.
- **RustRight already owns.** Reading the step list, refusing a bad one, keying and reuse. The generator only writes what the gate reads.
- **Interface.** `rightkit sync`, `rightkit sync --check`.
- **Tested by.** `internal/generate/generate_test.go`: the six reference applications are in sync; determinism; the gate's shape; CI only for public; sidecars; one pass off; sealed signing; drift.

### 2.4 `door` (the three commands)

- **Why.** The owner asked for three commands with no manual step, and `gate run` alone returns when jobs are queued, not when they end (`RECEIPTS.md`: "an exit code of 0 from `gate run` means answered, not passed").
- **Owns.** Naming the commit, one request to the gate, waiting for the jobs the gate named, and a truthful summary. About 300 lines.
- **RustRight already owns.** Everything else. The door runs no check, starts no compiler, holds no cache, no state, no queue, no lock, no retry. A busy workspace is watched by job name, not asked for again. With the gate down it stops.
- **Interface.** `rightkit check|compile|ci`, `--commit`, `--workspace`, `--one-shot`, `--json`, `--timeout`. Exit codes are the gate's.
- **Tested by.** `internal/door/door_test.go` (15 cases against a scripted gate) and the run through the real gate.

### 2.5 `release` (package steps, floor, admission, publication)

- **Why.** Packaging needs two small helpers inside the gate's job; the floor needs RightKit's half; and publication must take the gate's stored bytes and no others (X: E2).
- **Owns.**
  - `rightkit step stage-sidecars` and `rightkit step collect`: ordinary package steps the gate runs and stores.
  - `rightkit <gate-standard> floor`: runs RustRight's check, then the drift check.
  - `rightkit package` and `rightkit release`: preflight, one gate run to the package stage, verification, upload, read-back, record.
- **RustRight already owns.** Running and keying the package steps; storing their declared output with SHA-256 sums; noticing a damaged store and rebuilding it; sealed signing authority.
- **Interface.** `docs/INTERFACES.md` sections 3 to 6.
- **Tested by.** `internal/release/release_test.go` (12 tests) and the real-gate run, steps 8 to 10.

### 2.6 `rightkit-sign` (the sealed signer)

- **Why.** The gate gives signing authority only to a program pinned by absolute path and SHA-256 that it starts itself. Folding the signer into `rightkit` would change that digest with every RightKit release and give signing authority to the program that parses repository files.
- **Owns.** Asking `gate authorize --operation sign`; running the machine's own signing commands over the declared artifacts.
- **Configuration.** `signing.json` beside the program, where only an administrator can write. No identity or secret is in a repository, a step's environment or a cache key.
- **Status.** Written; **not run**. The policy ships with no signer digest, so no reference application signs. See `docs/NOT-VERIFIED.md`.

## 3. The floor

`floor.json` in the gate's home pins two programs:

```json
{"cmd": ["/abs/rightkit", "/abs/gate-standard", "floor"], "sha256": ["<rightkit>", "<gate-standard>"]}
```

`rightkit floor-pin <gate-standard>` prints it. Every `gate.json` names it as
`{"id": "standard", "standard": true}` and can give it no command or scope. The
gate runs it over every commit before anything compiles and checks both digests
first. This is where standardization is enforced, and it has one implementation
of each rule: RustRight's for the app standard, RightKit's for "the generated
files are what `rightkit.json` gives". `STANDARD.md` says two checks "wait for
RightKit to name them": that the workflow is the shared template byte for byte,
and a least RightKit version. The floor answers both. The workflow is compared
byte for byte, and the machine's pinned digest is the RightKit version.

A repository with no `rightkit.json` is held to the standard only (RustRight's
own repository is one). RightKit will not package or release it.

## 4. Versions and distribution

- RightKit has one version. It is built from source with Go, as the gate is: `go build -ldflags "-X main.version=1.2.3" ./cmd/rightkit`. There is no registry package and no installer.
- **Machines** hold one RightKit, installed beside the gate where only an administrator can write, and pinned by digest in `floor.json`.
- **Applications** do not choose a version. `rightkit sync` records in `rightkit.json` the version that last changed a generated file. That is the tag a CI run builds. The record moves only when a generated file changes, so a RightKit release that changes nothing for an application does not touch it.
- **Compatibility is byte equality, not a version rule.** A newer RightKit accepts an older application exactly when it would generate the same files.
- **A policy change** (a new Rust release, a new gate commit) is one RightKit release, one new pin on each machine, and one `rightkit sync` commit per application whose files change. Class A names every application that has not moved yet, in seconds, before any compile.

## 5. What an application is

See `docs/INTERFACES.md` section 7 for the full contract. In short:

| File | Written by | Rule |
|---|---|---|
| `rightkit.json` | the application | the only build configuration written by hand |
| `gate.json`, `rust-toolchain.toml`, `.github/workflows/gate.yml` | `rightkit sync` | committed, never edited; the floor compares them |
| each Cargo root's `Cargo.toml` | the application | exactly `[profile.release] strip = "symbols"`; no other profile (gate-standard P1, P5) |
| `Cargo.lock`, `pnpm-lock.yaml` | the tools | committed |

Four workspace kinds cover the suite: `rust`, `tauri`, `go`, and `custom` (the
application's own commands, for a web frontend, a mobile shell or a native
sidecar). A repository may hold any number of workspaces; each is one job.

## 6. Lifecycles

`docs/LIFECYCLE.md` traces build, CI, caching, testing and release, scenario by scenario.

## 7. What is deliberately absent

No second gate, broker, scheduler, cache, resident service or queue. No row
cache or pass memory. No receipts, signatures, nonces or keys in a build. No
exception ledger, local-build grant or approval file. No git hook. No host
launcher or sealed-gate folder. No per-application build script. No
`--skip`, `--force`, `--no-cache` or job-count option on any command. No
configuration file beyond `rightkit.json` (the generated files are outputs).

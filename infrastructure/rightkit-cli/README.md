# rightkit (reference implementation)

Go, standard library only. Two programs: `cmd/rightkit` and `cmd/rightkit-sign`.

```
go build -trimpath -ldflags "-X main.version=1.0.0" -o rightkit ./cmd/rightkit
go test ./...                       # everything but the real gate
RIGHTKIT_E2E_GATE=/path/gate RIGHTKIT_E2E_STANDARD=/path/gate-standard go test -count=1 -v ./e2e
```

| Package | What it is | Lines (no tests) |
|---|---|---|
| `internal/policy` | the suite's shared settings, `policy.json` | small |
| `internal/spec` | `rightkit.json`: schema and structural validation | about 380 |
| `internal/generate` | `gate.json`, `rust-toolchain.toml`, the workflow; the drift check | about 480 |
| `internal/door` | the three commands | about 330 |
| `internal/release` | package steps, the floor, admission and publication | about 800 |
| `internal/testutil` | a scripted stand-in for `gate`, `gh` and `gate-standard`, for tests only | |
| `e2e` | the minimal application through the real gate; skipped, and says so, unless the two variables are set | |

The generator and E2E tests read the reference applications from `testdata/apps/`.
Also supports drop-in `rightkit-gate --to check|compile|ci` invocation (strictly G17's three door commands), enforces G16's 60-minute cap, refuses `--one-shot` on developer hosts without `GITHUB_ACTIONS=true` or `RIGHTKIT_ALLOW_ONESHOT=1`, reads `rightkit.json` from the exact requested commit on release, enforces `K18`/`GC-T25` (`attempt == 1` + `headSha`) on CI qualification, and verifies releases strictly against `rustright@fbd696b0`'s authoritative `stored` folder + `sha256` digests (`RR-1`, with zero `jobs/` fallback).

Architecture & migration docs are in `docs/` (`MASTER-SPEC.md`, `DECISIONS.md`, `MIGRATION.md`, `RUSTRIGHT-CHANGES.md`, `ADVERSARIAL-REVIEW.md`).

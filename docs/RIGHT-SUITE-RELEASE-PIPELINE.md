# Right Suite release pipeline: target contract

This file holds the bounded target contract that rightkit#397 ("dev hot-reload loop" and "linux target") needed. The command surface is in
`packages/release/README.md`; the gate is in `docs/GATE-CONTRACT.md`; the pipeline stages are in `docs/PIPELINE-ARCHITECTURE.md`. Read them for
everything else.

## Targets

| Target | Dev lane (`right-release dev`) | Release lane (`right-release build`, `publish`) |
|---|---|---|
| macOS | Tauri DevID or assembled app: built, signed with the product identity, installed in place | signed, notarized, sealed |
| Windows | Tauri Authenticode or NSIS install, assembled app: built, signed, installed in place | signed, sealed |
| iOS, Android | device or simulator install | TestFlight, Play internal track |
| Linux | `development.targets.linux`: build, and (with `archive`) one tarball per architecture plus a digest manifest a guest link pins (rightkit#1230), from a clean checkout only | **none** |

**Linux is not a release target.** Adrian, 2026-11-03: "linux is the wrong target and it has to be only where we have brokers i.e. mac and windows".
A Linux host or hosted CI runner is a throwaway container (qualification and the dev archive), never a shipped, signed or published product. The
catalog and planner may name `*-unknown-linux-gnu` triples; no `targets.linux` release recipe, signing path or upload exists, and none is added
without a new written decision from Adrian.

## Dev loop

**There is no separate hot-reload loop.** GATE-CONTRACT GC-A07 (Adrian, 2026-11-02): "Dev is the installed app; there is no debug copy; QA journeys
run after the build." Amended 2026-12-02 (ADR-0005): there is one build, so there is no development loop in the release tooling and no `right-release dev`.
QA runs against an install of the sealed package output, driven through the owner door of `rightkit-control`, with the journey binary the compile stage
recorded. The release tooling does not start a Vite dev server, does not hand a `TAURI_CONFIG` to `build.rs`, and does not watch files; an app's own
`pnpm dev` is the app's, outside the gate, and proves nothing about a build, QA or a release.

The release lane refuses the old `rightkit-qa` embedded control server (marker `RIGHTKIT-QA-CONTROL-SERVER-PRESENT`), the web QA marker `RIGHTKIT-QA-WEB-COMPILED`,
`__RIGHTKIT_QA__` and the retired per-app QA flags, and admits `rightkit-control` only as the pinned published crate (`control-service-pin.json`).

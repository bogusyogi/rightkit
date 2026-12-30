# Running journeys

Use the [shared architecture](design/SUITE-QA-ARCHITECTURE.md) & [test standard](E2E-TESTING-STANDARD.md). The app supplies the manifest, external Go tests & its private entry. The runner consumes stored binaries. It never builds the app.

## Prepare

1. From the app checkout, select the exact clean commit. Build the named workspaces through Gate, including the test program and private dev entry. Keep the production package separate.
2. Use `qa-journeys` from the RightKit `qa-owner-go` output. Set the app's documented test opt-in. Use headless execution, a disposable identity & scratch data. Confirm the dev binary and helper match the intended build. Do not print credentials.
3. Set `SHA` to the full commit ID, `CASE` to the chosen leaf, and `OUT` to a fresh absolute evidence path. From the app root, with the stored runner on PATH, run

```sh
qa-journeys check --root .
gate stored . --commit "$SHA" --to build --workspace "$QA_WORKSPACE" > "$QA"
gate stored . --commit "$SHA" --to build --workspace "$DEV_WORKSPACE" > "$APP"
gate stored "$RIGHTKIT" --commit "$RIGHTKIT_SHA" --to build --workspace rightkit-agent-tools > "$TOOLS"
qa-journeys run --root . --commit "$SHA" --stored "$QA" --stored "$APP" --stored "$TOOLS" --out "$OUT" --id "$CASE"
```

Keep the three records outside the checkout. The first holds the test program. `[programs]` in `journeys.toml` names the dev app & `right-ctl` in the other two, & the runner grades a desktop session only if it ran exactly those files. A run without desktop cases needs the first record alone.

The same arguments work in PowerShell with variables set for that session. Omit `--id` only when the complete selection is appropriate. A skipped or unrun case never counts as a pass. The runner returns 0 for success, 1 for a failed run & 2 for refusal or no execution.

## Managed desktop sessions

Declare `surface = "dev"`, a named `batch` & `reset = "verified"` or `"restart"`. Use a dedicated batch for a single case. A group has members instead of a test. Focus-sensitive work is `surface = "native"` with the same batch & reset: its session may show the window, & its app build is proven. A native case without a managed session passes only as "app build not checked". A receipt does not record the app's system permissions. Do not use the installed app to substitute for an unavailable development entry.

Run through `rightctl.NewSuite`, call `suite.Run` in the test program's `TestMain` & obtain a session for each leaf. Verify the external observation before grading it. At cleanup, reset the fixture, read its state back & call `BaselineVerified` only on success. If a journey has already failed, call `RecoveryVerified` only after independent successful cleanup & readback. Never call either method on reset failure. A recovery receipt preserves failure & forces a fresh process for the next case.

Inspect each leaf, worker identity, private app & helper digests, observed effect, baseline & close result. A failed close or clean-up fails the program & the verdict; each test keeps the outcome it reported. A program that stops early keeps the outcomes that ended before: the test that ran is failed, the rest are missing. A skipped test needs no baseline, but the tests after it in the batch are blocked, since nobody checked the data.

`result.json` keeps four facts apart: each test's outcome, and in `session` the `close`, the `restore` (`verified`, `unchanged` for an isolated session, or `failed`) & the `reopen` of the normal product. Give `rightctl.Config.Reopen` for an app whose own data is copied: start the product, read something back & quit it. Without it the receipt says `not-checked`; do not report that as a pass. `host` names the login session & whether the run came over SSH: compare a run at the desk with one over SSH on the same `app_sha256`. Preserve pending journals for the recovery owner. Report actual versus expected & sanitized evidence. Never publish, sign for release or package the dev entry.

## Moving an app from the old QA

1. Take out of the shipped crate: `rightkit-control`, `rightkit-qa`, a `qa-native` feature & the code behind them. The release tools refuse an app that contains any of them. An app that agents command in its shipped form serves those commands with `rightkit-agent-tools`.
2. Add an unpublished `<app>-dev` crate that depends on the app's library & on `rightkit-qa-host`, as `desktop-app-template/crates/dev` does. What QA needs from the app goes into its `QaApp`, not into the app.
3. Write the journeys as Go tests on a managed session, as above.
4. In `journeys.toml` name the app & `right-ctl` under `[programs]`, & give each desktop journey a surface, batch & reset.
5. Delete `rightkit-qa.toml`, owner passes & the old runners once the same journeys pass here.

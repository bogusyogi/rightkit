# Running an app's journeys

The one procedure for every app. An app's own docs link here and add only its journey ids and its own switches.

## Which path

- **A journey that drives the app:** only through the app's `<app>-dev`. `right-ctl qa open --app <app>`, then `see`, `click`, `type` and `shot`, then `right-ctl qa close`. The rules are in [SUITE-QA-ARCHITECTURE.md](design/SUITE-QA-ARCHITECTURE.md), section 6.
- **The app has no `<app>-dev` yet:** its driven journeys are `not run`. Add the entry (`rightkit-qa-host`, `QaApp`); `heardright-dev`, `viewright-dev` and `stream-dev` are examples.
- **A journey about the installed package that does not drive the app** (files, signature, version, command line): as below.

The owner pass is dropped (Adrian, 21 and 27 December 2026). Mint none and ask for none. Old code in `qa/go` and `rightkit-control` still checks for one; a journey that stops there belongs on `<app>-dev`.

## Where to run

Run from the desktop session of the machine under test, never over plain SSH. A program started over SSH has no window session: on the Mac `open` fails, and on Windows the app gets no desktop.

- Dell, from the Mac: `win --desktop "<command>"`.
- Mac, from the Dell: ask a chat that runs in the Mac's desktop session, through Pulse chat.

## Installed app, step by step

1. Build the journeys: `gate build . --commit <sha> --workspace <the app's journey workspace>`, then `gate stored . --commit <sha> --to build --json > stored.json`.
2. Quit the app and its helpers in the normal way. The snapshot waits 10 seconds for them, then refuses; it stops nothing itself.
3. Set the environment of the run:

   | Variable | Value | Why |
   |---|---|---|
   | `RIGHT_RELEASE_QA_STAGE` | `installed` | without it an installed app is refused |
   | `RIGHTKIT_QA_TIER` | `all`, or the tiers you want, comma separated | the default is `fast`; other journeys report `tier full not selected` |
   | the app's own switch | see the app's docs | its journeys do nothing without it |

4. Run: `qa-journeys run --commit <sha> --stored stored.json --out <new folder>`, with `--id` for a single journey.
5. Read `result.json`. A blocked or skipped journey is not a pass.

`RIGHTKIT_QA_TIER` can also go in the app's `.cache/qa/settings.env`. `RIGHT_RELEASE_QA_STAGE` is read from the environment only.

## The owner's data

Before the first journey the run copies the folders named in `[snapshot]` of `rightkit-qa.toml`, and puts them back afterwards.

- `snapshot failed before launch: copy does not match source: differs <file>`: something wrote that file during the copy. If it is a log that other programs append to, add it to `[snapshot].exclude`. If it is real data, find and stop the writer.
- `restore-marker.json` under `<managed root>/snapshots/<app>/` belongs to a run that did not finish. The next run of **any** app settles it. If that run had started the app, the copy is put back over the live data. If it had not, live data is left alone and the copy moves to `<managed root>/set-aside/`.
- After a crashed run, settle it before the app is used again: whatever is written after the crash is replaced by the copy. If the app has been used since, or the marker has no `started` field (older kit), start no run. Move the folder `<managed root>/snapshots/<app>` to `<managed root>/set-aside/` first. Move it, never delete it: it holds the owner's data.

## Refusals

| Message | Do |
|---|---|
| `open exited exit status 1: ...` | You are not in the Mac's desktop session; see "Where to run". The text after the status is `open`'s own. |
| `owner pass refused: ...` | The journey uses the dropped owner door. Move it to `<app>-dev`; mint no pass. |
| `tier ... not selected` | Set `RIGHTKIT_QA_TIER` (step 3). |
| `<app> is running` | Quit it (step 2). |

# Changelog

## 0.3.0
- `./views/Chat`: the outcome of a send belongs to the chat it went to. With another chat chosen meanwhile, its receipt or error is not shown there, that chat's draft is kept, and a slow send holds up only its own chat.
- `./views/AskConversation`, `./views/Send`, `./views/AlwaysOn`: the agent conversation, sending to a nearby device, and choosing the always-on computer; the host passes the client, page parts, words and classes. Moved from an app. Additive.
- `./views/Chat`: the chats page (send, unread replies, link and unlink computers); the host passes the client, words, classes, icons and the storage keys for the kept chat and draft. Moved from an app. Additive.
- `./views/Inbox`, `./views/Standing`, `./views/NeedsYou`, `./views/TaskRecords`: the assistant inbox, standing instructions, requests and approvals, and task records with an agent page; the host passes the client, owner check, words and classes. Moved from an app. Additive.
- `./views/Guests`, `./views/PhonePairing`, `./views/BrowserLogins`: guest links, phone pairing with per-phone access, and the sign-in approvals of paired computers; the host passes the client, owner proof, link scheme, QR colours, words and `classNames`. Moved from an app. Additive.
- `./views/Devices`: `DevicesView`, the paired-devices page (add, join, approve behind the owner proof, admit, allow, revoke, owner keys, peer-run grants); the host passes the client, the owner proof and its card, words and `classNames`. Moved from an app. Additive.
- `./overview`: the headless parts of a home page: `useOverviewReadings(client)` (status every 3 s, drives every 30 s, the saved cleanup, app and update reports, a 40-point rolling series), `measuredDrives`, `fullestDrive`, `usedFraction`, `usageRows`, `worstByLevel`, `swapIsBusy`, `latestNetworkRate` and `splitUnit`. The page, its cards and its words stay with the host.
- `./levels`: `Level`, `levelFor` (warn and bad thresholds are arguments), `pressureLevel`, `maxLevel` and `levelRank`; the Monitor view uses the same `pressureLevel`.
- `./views/Monitor`: `MonitorView`, the process monitor (pressure notice, history charts, process table with quit, force quit and Inspect), with its words under the `monitor` labels. The host passes `system` and `sourceDown` for its sensor readings, `onWatchSensors` and `ownProcessNames`.

- Every word the views and charts show is now a label. `./labels` adds `systemLabels` (neutral English defaults), `SystemLabelsProvider` (`labels`, `locale`), `useSystemLabels` and `dateLocale`; without a provider the defaults apply. The defaults no longer name the host: `appName` is not interpolated into view copy, so a host that wants its name passes the strings that carry it.
- The Activity, Apps, Cleanup, Drive Health, Duplicates, Storage and Chrome snapshot views take the newer host behaviour: timeline paging through `useActivityTimeline`, one duplicate review per host client, a Storage notice for a scan lost to the engine memory limit, `scanOn` and `duplicatesOn` switches, grouped network volumes, moved and trashed items dropped from the saved scan, a reviewed Cleanup confirmation that closes when its items change, 200 rows per Cleanup list, and an app update undo action.
- Breaking: `SystemClient` requires `dropScanItem(path)` (`tauriSystemClient()` implements it as `scan_drop`). `ago` and `reclaimableNote` take optional labels. The `ESTIMATE` and `trashFreesNothing` exports are gone (`storage.estimate`, `storage.trashFreesNothing`), `upTo` takes the labels first, and `isWarning` comes from `./healthReadings` only.
- `ScanStatus.interrupted`, `InterruptedScan`, `CleanupFinding.needs_admin` and the `"undo"` update state are typed. Views are exported as `./views/*`.

## 0.2.3

- `AppUpdate.state` gains `"undo"`, the row `rightkit-app-manager` 0.2.6 reports for an automatic upgrade that can be put back.

## 0.2.2

- Added three presentation-neutral entries moved from Pulse's hub (`./chartGeometry`, `./healthReadings`, `./duplicateReview`): chart geometry and drive-health readings as pure functions, and a duplicate-review controller bound to the host client it was created with (retains pending operations across remounts, rejects stale Home replies, applies confirmed moves and requires a new scan after an uncertain move result). The product screens, copy and palette stay with the host.
- Added `./activityTimeline` and the `ActivityPage*` / `ActivityTotal` types: paged Activity over `rightkit-logs` 0.4.5 timeline snapshots, with stable occurrence identities, an exclusive matching cursor with explicit exhaustion, ordered merge and coordinated requests that ignore stale completions; a failed or expired refresh keeps the rows already loaded and an older page of a frozen snapshot reads with warnings. `SystemClient` gains the page call (`tauriSystemClient()` implements it).
- Added `./processHistory` (`recordProcessHistory(history, rows, now)`, `processHistoryKey`, `ProcessSample`, `ProcessHistory`, `HISTORY_SAMPLES`, `HISTORY_PROCESSES`): one history per process, keyed by pid and start time so a reused pid starts empty, members kept in order, 120 samples per process and 2,000 processes at most, and a disk rate that is dropped when there is no previous reading, the lifetime total went backwards, the member set changed, or the gap is over ten seconds. The chart rendering, labels and layout stay the host's. Moved from Pulse's `Monitor.tsx` (the same logic as the copy in `@rightkit/agent-ui-approvals`).
- Added `./visiblePoll` (`startVisiblePoll(read, ms, apply)`, `useVisiblePoll(read, ms, apply)`, `PollOutcome`): reads at once, on every tick of `visibleInterval` (skipped while the host's window is hidden, run once when it is shown again) and hands each outcome to `apply`; a reply after disposal and a reply older than one already applied are ignored. Replaces the per-probe `useEffect` + `visibleInterval` + `alive` pattern Settings repeated for the disk-index health (10 s), the Full Disk Access probe (3 s) and the Windows permissions list (3 s); the hook keeps the latest `read` and `apply` without restarting the poll.

## 0.2.1

- Added: `./tauri` entry with `tauriSystemHost({ appName, storagePrefix }, options?)` (the whole `SystemHost`), `tauriSystemClient()`, `tauriAppsClient()` and `tauriSystemSubscribe(options?)`: the 0.1.x commands and argument shapes, the `metrics_*`, `activity_lease`, `cleanup_history` and `initial_app` commands the views called directly, and the 9 events, with `listen` and `events` options. Dependency added: `@tauri-apps/api`, used by that entry only.

## 0.2.0 (unpublished)

Taken on the recommended option of the shape review, pending the owner's confirmation.

- BREAKING, transport injected: no `@tauri-apps/api` import and no command name is left in the package. `api` and
  `appsApi` are the host's `SystemClient` and `AppsClient` (typed interfaces), configured once with
  `configureSystemHost({ client, apps, subscribe, appName, storagePrefix })`; native events arrive through the
  typed `subscribe` (`SystemEventMap`). Cleanup's private second client over the same commands is gone (it uses
  `api.cleanup*`, with `cleanupHistory` added and its result types merged into the client's); metrics, the
  activity lease, `initial_app` and the window-visibility event go through the clients too.
- BREAKING, product strings host-supplied: "Pulse" in Cleanup, Activity, Storage, Drive health and Apps is
  `appName`; the `pulse.hub.*` local-storage keys are `storagePrefix` + the view's key.
- BREAKING, non-system modules out:
  - deleted (Pulse keeps its own copies in its hub; the owning packages are `@rightkit/agent-ui-*` for chat,
    `@rightkit/onboarding` for onboarding, `@rightkit/legal-ui` for legal): `views/Chat`, `chat.css`,
    `onboarding/*`, `lib/legal`, `lib/onboardingSettings`, `lib/rk` (logging and device clients created at
    import time), and the unused nearby-sharing client (`shareApi`; nearby sharing is `@rightkit/send-ui`'s);
  - moved to `@rightkit/agent-ui-approvals` (`src/remote`), the Pulse hub screens that are their only users:
    the device-link, remote-approval, remote-unlock, browser-login, secure-box and notch-setting clients and
    types, `views/LauncherSettings`, `views/NearbySettings`, `views/settingsKit`, `lib/qr`, `lib/chatKind`,
    `membrane.css`, `settings.css`.
- Dependencies removed: `@tauri-apps/api`, `@rightkit/legal-ui`, `@rightkit/logs`, `@rightkit/onboarding`,
  `@rightkit/tauri`, `@rightkit/tauri-shell`. Exports: `./host` added; `./lib/qr`, `./onboarding/gate`,
  `./views/LauncherSettings`, `./views/NearbySettings`, `./views/settingsKit`, `./views/membrane.css`,
  `./views/settings.css` removed.
- Monitor and Overview are not added: they sit in `@rightkit/agent-ui-approvals` (`src/remote`) with Pulse's other
  hub screens; the description no longer names them.

## 0.1.0

- First release. System monitor views (activity, storage, cleanup, duplicates, drive health, apps, chat) and chart helpers for desktop utility apps.

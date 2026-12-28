# @rightkit/system-ui

System views for desktop utility apps: Drive health and Activity, with the chart and live-metrics
helpers. The views hold no IPC and no product: they render over typed clients the host supplies. Storage and Duplicates ship only their logic hooks: `useStorageScreen`, `useItemPreview` (`/storageScreen`) and `useDuplicatesScreen` (`/duplicatesScreen`). Apps and Cleanup ship only their logic hooks: `useAppsList`, `useAppDetail`, `useStartsByItself` and `useCleanupScreen`.

| Item | Value |
|---|---|
| Where it runs | App webview UI (React) |
| Version | 0.4.0 |
| License | MIT OR Apache-2.0 |

## Entry points

| Import | Contents |
|---|---|
| `@rightkit/system-ui` | The views, the clients (`api`, `appsApi`) and their types, the host contract, chart and metrics helpers. |
| `@rightkit/system-ui/host` | `configureSystemHost`, `systemHost`, `SystemHost`, `SystemEventMap`. |
| `@rightkit/system-ui/api` | `SystemClient`, `AppsClient`, the data model and formatting helpers (`bytes`, `ago`, `tone`, ...). |
| `@rightkit/system-ui/metrics`, `/activityLease`, `/visible`, `/monitorModel` | Live metrics, the activity lease, visibility-aware intervals, the process monitor's state and rules (`useMonitorModel`, `isSystem`, `comparator`). |
| `@rightkit/system-ui/chatCalls`, `/chatCallPicker` | The `@` calls of a chat composer: `useChatCalls` state and rules, and the unstyled picker, chip and origin card, worded by the host. |
| `@rightkit/system-ui/storageScreen` | Storage logic: `useStorageScreen`, `useItemPreview`, and the group and pane rules (`VISIBLE_GROUPS`, `VISIBLE_NOTES`, `actionable`, `onNetwork`). |
| `@rightkit/system-ui/duplicatesScreen` | Duplicates logic: `useDuplicatesScreen`. |
| `@rightkit/system-ui/tauri` | `tauriSystemHost`, `tauriSystemClient`, `tauriAppsClient`, `tauriSystemSubscribe`: the Tauri implementation (the only entry that imports `@tauri-apps/api`). |

## Chat calls

`useChatCalls().submit(text)` answers what the composer must do:

| Outcome | The host |
|---|---|
| `message` | Sends `text` and `references` through its usual send and drops the draft. |
| `called` | Drops the draft; the chip is cleared and the card follows the call. |
| `not_taken` (`state`: `refused` or `expired`) | Keeps the draft. The chip stays and the card shows the state and why; another Send is a new call. |
| `refused` (`reason`: `gone`, `changed`, `unavailable`, `empty`) | Keeps the draft and says why in its own words; nothing was sent. |
| `unknown` | Keeps the draft. Sending the same again reuses the call id. |
| `busy` | Keeps the draft; an earlier Send is still out. |

A `refused` or `expired` that arrives later, through `update`, changes only the card: the draft was dropped on `called`.

## Labels

The package holds no wording. `@rightkit/system-ui/labels` exports only the `SystemLabels` type, the `SystemLabelOverrides` type, `SystemLabelsProvider` and `useSystemLabels`. The app must wrap the views in `<SystemLabelsProvider labels={...} locale={...}>` and pass a complete label set (`storage`, `api`). `useSystemLabels` throws outside the provider, and the provider does not merge defaults.

## Host contract

Call `configureSystemHost` once per window, before rendering:

| Field | What the host supplies |
|---|---|
| `client` | `SystemClient`: storage scan and search, file identity and actions, disks, processes, cleanup, duplicates, drive health, activity, metrics and the activity lease, over the host's own transport. |
| `apps` | `AppsClient`: the app inventory, updates, startup items and the app to open at start. |
| `subscribe` | Typed events (`SystemEventMap`): index changes, app rows, icons, update jobs, leftovers, and the window's `visibility` (polling pauses while hidden). |
| `appName` | The product name in user-facing copy. |
| `storagePrefix` | Prefix of the local-storage keys the views keep their selection under. |

`api` and `appsApi` are the configured clients; a call before `configureSystemHost` throws.

### Tauri host

```ts
import { configureSystemHost } from "@rightkit/system-ui/host";
import { tauriSystemHost } from "@rightkit/system-ui/tauri";
configureSystemHost(tauriSystemHost({ appName: "Your App", storagePrefix: "your-app.hub." }));
```

The commands and arguments are the ones 0.1.x called (the `SystemClient` and `AppsClient` commands and 9 events); the
app's `src-tauri` must serve them. Options: `listen` (how events reach the window, default Tauri's) and `events` (native
event names; the visibility event defaults to `hub-visibility`). That one call is also all a host needs for
`@rightkit/agent-ui-approvals`' Monitor, Overview and Settings screens, which read `api` and `appsApi` from here and
throw until `configureSystemHost` has run.

## Not here

Chat, nearby sharing, launcher settings, onboarding, legal, QR and the device-link, remote-unlock, browser-login
and secure-box clients are not system UI: see CHANGELOG 0.2.0 for where each went.

## Testing

```sh
pnpm --dir packages/system-ui typecheck
```

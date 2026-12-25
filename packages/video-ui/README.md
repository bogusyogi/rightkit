# @rightkit/video-ui

Video editing logic over a video engine and preview session the host app supplies: the host
contract, the typed engine client, timeline edits and gestures, transcript and caption rules, the
playback session hooks, the job hooks of a desktop video app and its services. It ships no screens,
styles, icons or wording. The host draws its own and passes the words in.

| Item | Value |
|---|---|
| Where it runs | App webview UI (React) |
| Version | 0.3.0 |
| License | MIT OR Apache-2.0 (vendored hyperframes pieces: Apache-2.0, see `src/editor/NOTICES.md`) |

## Entry points

| Import | Contents |
|---|---|
| `@rightkit/video-ui` | The host contract, editor logic, typed video engine client, playback and engine hooks (a deliberate list in `src/index.ts`). No Tauri import. |
| `@rightkit/video-ui/app` | Everything the root exports, plus the app services: demo mode bindings and `useDemo`, `logs`, `licenseClient`, `createUpdates`, `themeStore`, `shellBridge`, `quitNow`, `mediaAdapters`, the settings and models ports, pickers, GenRight and model helpers and `videoAppHost`. No Tauri import: it runs over the installed host's `app` part. |
| `@rightkit/video-ui/workspace` | Headless hooks for the host's screens: projects, assembly, progress, sources, exports, recipes, Shorts, phrases, retention, assets, settings and the timeline editor. |
| `@rightkit/video-ui/tauri` | `tauriVideoHost()`: the Tauri `VideoHost`, `app` part included, and `shell`, the app's `@rightkit/tauri-shell` instance. The one entry that imports Tauri. |

## Host contract

Install the host once at startup, before rendering:

```ts
import { installVideoHost, type VideoHost } from "@rightkit/video-ui";

installVideoHost({
  engine: { call, onEvent, status },          // the app's video engine (sidecar call, events, lifecycle)
  playback: { open, refreshFinishing, close, status, control, frame, setGain }, // native preview session
  assetUrl: (path) => convertFileSrc(path),   // a URL the webview can load for a local file
  allowMediaScope: (paths, recursive) => ..., // grant the webview the project folders
  mediaSourceId: (path) => ...,               // registered id for @rightkit/media-ui playback
  revealPath: (path) => ...,                  // show in the file manager
  app: { ... },                               // only for @rightkit/video-ui/app (below)
} satisfies VideoHost);
```

A Tauri host implements `engine` over `@rightkit/tauri-shell` (`shell.engine.callTagged`,
`shell.engine.onEvent`, `shell.engine.status`) and `playback` over its preview commands; the video
engine serves the methods of the RightKit video crates (`rightkit-video-project` with
`engine-commands`, `rightkit-autoedit`, `rightkit-shorts`, `rightkit-motion`).

The typed client (`engineCall`, the `lib/media` wrappers such as `projectShow`, `transcriptShow`,
`colourGet`, `thumbnails`, `playbackOpen`) runs over the installed host.

## The app entry

`@rightkit/video-ui/app` needs the host's `app` part (`VideoAppHost`): the native command bridge
(`invoke`, `listen`) the licence and logs clients, demo mode and media playback derivatives run over,
`onEngineRaw` (every engine frame, for progress readers), the window (`minimize`,
`toggleMaximize`, `close`, `setFullscreen`), `onDragDrop`, the pickers (`pickFolder`, `pickFile`,
`pickFiles`), `appVersion`, `checkUpdate`, `relaunch`, `quit` and `exit`. Without it,
`videoAppHost()` throws and names the fix.

```ts
import { installVideoHost, setPickerWords } from "@rightkit/video-ui/app";
import { tauriVideoHost } from "@rightkit/video-ui/tauri";

installVideoHost(tauriVideoHost());
setPickerWords({ mediaTitle, mediaFilter, filesFilter });
```

The other words go where they are used: `createModelsBackend(words)`,
`createHostSettingsBackend(staleMessage)`, `createUpdates(deferReason)`,
`editorShortcuts({ group, labels })`, `useVideoRecipe({ words, ... })`,
`progressViewModel(progress, failedMessage, ...)` and `demoErrorMessage(e, fallback)`.

`tauriVideoHost()` calls these commands, so the app's `src-tauri` serves them: the
shell host (`rk_shell_*` through `@rightkit/tauri-shell`), `playback_open`, `playback_refresh_finishing`,
`playback_close`, `playback_status`, `playback_control`, `playback_frame`, `playback_set_gain`,
`media_scope_allow`, `authorised_media_source_id`, `reveal_path`, `prepare_registered_media_playback`,
`cancel_media_playback`, the `rightkit_license_*` and `rightkit_logs_*` commands and the `demo_*` commands
and events; plus the Tauri plugins `process`, `updater` and `dialog`.

Build switches stay typeof-guarded: `__RIGHTKIT_QA__` (QA dialog answers), as the host's Vite
`define` sets it.

## Peer dependencies

`react`

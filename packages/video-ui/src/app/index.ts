// @rightkit/video-ui/app: the app-level services of a desktop video app (pickers, licence, logs, updates,
// settings and model ports, agent demo mode) over the installed `VideoHost`, including its `app` part. A
// superset of the root entry: everything `@rightkit/video-ui` exports is exported here too. No screens,
// styles or wording: the host draws them and passes the words in. The Tauri host is `tauriVideoHost()` on
// `@rightkit/video-ui/tauri`.

// The root entry: host contract, editor logic, typed engine client, hooks.
export * from "../index.js";
export { videoAppHost } from "../host.js";
export type {
  VideoAppHost,
  VideoDialogFilter,
  VideoDragDropEvent,
  VideoEngineRawEvent,
  VideoPickOptions,
  VideoUpdateCheck,
} from "../host.js";

// Agent demo mode.
export * from "./demo/bindings.js";
export * from "./demo/useDemo.js";
export * from "./demo/view.js";

// The app's services, over the host.
export * from "./hooks/useProgress.js";
export * from "./hooks/useVideoAssembly.js";
export * from "./hooks/useVideoProjects.js";
export * from "./lib/assemble.js";
export * from "./lib/dialog.js";
export * from "./lib/engineRaw.js";
export * from "./lib/genright.js";
export * from "./lib/hostMediaAdapters.js";
export * from "./lib/mic.js";
export * from "./lib/models.js";
// 0.1.x root meaning: the model catalogue's kinds and rows (the root's lib/media names are shadowed here).
export type { ModelKind, ModelRow } from "./lib/models.js";
export * from "./lib/modelsBackend.js";
export * from "./lib/services.js";
export * from "./lib/settingsBackend.js";
export * from "./lib/shell.js";

// 0.1.x root names the 0.2.0 root does not carry: the flat action builders and the vendored timeline pieces.
export * from "../editor/actions.js";
export { errorText } from "../editor/adapter.js";
export * from "../editor/vendor/hyperframes/audioWaveformPeaks.js";
export * from "../editor/vendor/hyperframes/rulerGeometry.js";
export * from "../editor/vendor/hyperframes/useInspectorGestureTransaction.js";

export * from "./hooks/useVideoWorkspace.js";

export * from "./lib/progressViewModel.js";

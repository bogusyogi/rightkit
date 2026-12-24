// @rightkit/library-ui: one library contract (`LibrarySource`, `LibraryRow`, `LibraryDetail`) and the
// hooks, rules and data of a library list and reader, with no screens, styles or icons: the host draws
// its own. This entry holds no IPC: the host supplies the source. The logic of a download queue is on
// the `./queue` entry, which imports Tauri.

export * from "./contract.js";
export * from "./host.js";
export * from "./list/format.js";
export * from "./list/useGroupSelection.js";
export * from "./list/useLibraryActions.js";
export * from "./list/useLibraryQuery.js";
export * from "./list/useLibrarySelection.js";
export * from "./list/useOriginIcon.js";
export * from "./reader/find.js";
export * from "./reader/text.js";
export { countWords } from "./reader/text.js";
export * from "./home/metrics.js";
export * from "./home/recent.js";
export * from "./home/recent-rows.js";
export * from "./home/dashboard.js";
export * from "./history/delivery-row.js";
export * from "./transcribe/useFileTranscription.js";

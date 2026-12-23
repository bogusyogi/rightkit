// @rightkit/library-ui: one library contract (`LibrarySource`, `LibraryRow`, `LibraryDetail`), the
// list (HeardRight's History as the reference) and the reader (ScrapeRight's Detail as the
// reference). This entry holds no IPC: the host supplies the source. ScrapeRight's queue screens are on
// the `./queue` entry until a queue UI package exists; that entry imports Tauri and calls ScrapeRight's commands.

export * from "./contract.js";
export * from "./host.js";
export * from "./list/format.js";
export * from "./list/LibraryChrome.js";
export * from "./list/LibraryRows.js";
export * from "./list/LibraryScreen.js";
export * from "./list/OriginIcon.js";
export * from "./list/RecoveryBanner.js";
export * from "./list/useGroupSelection.js";
export * from "./list/useLibraryQuery.js";
export * from "./list/useLibrarySelection.js";
export * from "./reader/find.js";
export * from "./reader/LibraryReader.js";
export * from "./reader/ReaderChrome.js";
export {
  CarouselLayout,
  countWords,
  type DetailTab,
  FindBar,
  ImageGrid,
  MediaPlayer,
  readingMinutes,
  splitSlideText,
  textForTab,
  TranscriptBody,
} from "./reader/ReaderParts.js";
export * from "./ui.js";
export * from "./home/metrics.js";
export * from "./home/recent.js";
export * from "./home/recent-rows.js";
export * from "./home/dashboard.js";
export * from "./history/delivery-row.js";
export * from "./transcribe/useFileTranscription.js";

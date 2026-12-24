// @rightkit/library-ui/tauri: the Tauri `LibrarySource` for ScrapeRight's artifact library, the one place the
// list and reader contract meets Tauri. Pass it to the host's list and reader:
//
//   import { tauriLibrarySource, LIBRARY_SORT_VARIANTS } from "@rightkit/library-ui/tauri";
//   const source = tauriLibrarySource();
//   useLibraryQuery(source, ...)   // from "@rightkit/library-ui"; tabs: LIBRARY_SORT_VARIANTS
//
// Dictation hosts take `deliveryLibrarySource`, the source over their delivery history, with their own command
// names, row mapping and wording.
export { LIBRARY_SORT_VARIANTS, tauriLibrarySource, type TauriLibraryCommands, type TauriLibraryOptions } from "./tauriLibrarySource.js";
export {
  deliveryLibrarySource,
  type DeliveryHistoryPage,
  type DeliveryHistoryQuery,
  type DeliveryLibraryCommands,
  type DeliveryLibrarySourceOptions,
  type DeliveryRecoveryStatus,
  type SaveFileFilter,
} from "./deliveryLibrarySource.js";
export {
  createFileTranscriptionPort,
  type FileTranscriptionCommands,
  type FileTranscriptionDialog,
  type FileTranscriptionPortOptions,
} from "./fileTranscriptionPort.js";

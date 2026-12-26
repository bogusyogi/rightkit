// @rightkit/library-ui/tauri: the list and reader contract over Tauri. Dictation hosts take `deliveryLibrarySource`,
// the source over their delivery history, with their own command names, row mapping and wording.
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

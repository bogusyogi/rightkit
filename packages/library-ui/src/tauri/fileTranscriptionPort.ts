// The `useFileTranscription` port over a host's commands. The command names, the drag-drop binding and the dialog
// module are the host's. Imports no Tauri package.
import { saveDialogFilters, type FileTranscriptionPort, type FileTranscriptLike, type SaveDialogFilter } from "../transcribe/useFileTranscription.js";

export interface FileTranscriptionCommands {
  /** Takes `{ path }`. */
  transcribe: string;
  /** Takes `{ text }`. */
  copyText: string;
  /** Takes `{ path, contents }`. */
  writeText: string;
  /** Takes `{ removable }`. Leave out when the host has no permission recovery. */
  openPermissionSettings?: string;
}

/** The two dialogs, as `@rightkit/tauri/dialog` exports them. */
export interface FileTranscriptionDialog {
  pickFile(): Promise<string | null | undefined>;
  pickSavePath(options: { defaultPath: string; filters: SaveDialogFilter[] }): Promise<string | null | undefined>;
}

export interface FileTranscriptionPortOptions {
  invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  commands: FileTranscriptionCommands;
  onDragDrop: FileTranscriptionPort<FileTranscriptLike>["onDragDrop"];
  /** Loads the dialog module when first needed: `() => import("@rightkit/tauri/dialog")`. */
  dialog: () => Promise<FileTranscriptionDialog>;
}

export function createFileTranscriptionPort<R extends FileTranscriptLike = FileTranscriptLike>(
  options: FileTranscriptionPortOptions,
): FileTranscriptionPort<R> {
  const { invoke, commands, onDragDrop, dialog } = options;
  const open = commands.openPermissionSettings;
  return {
    transcribe: (path) => invoke<R>(commands.transcribe, { path }),
    onDragDrop,
    copyText: (text) => invoke<void>(commands.copyText, { text }),
    pickFile: async () => (await dialog()).pickFile(),
    pickSavePath: async (defaultName, ext) =>
      (await dialog()).pickSavePath({ defaultPath: defaultName, filters: saveDialogFilters(ext) }),
    writeText: (path, contents) => invoke<void>(commands.writeText, { path, contents }),
    ...(open ? { openPermissionSettings: (removable: boolean) => invoke<void>(open, { removable }) } : {}),
  };
}

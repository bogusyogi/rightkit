import type { PickFileOptions, PickFolderOptions, SavePathOptions, Shell } from './index.js';

/**
 * The shell's file, folder and save pickers for a window that may run without a shell (a browser preview). Each resolves
 * to a full path, or `undefined` when the person cancels; with no shell it rejects and says so.
 */
export function shellPickers(shell: Pick<Shell, 'dialogs'> | undefined, unavailable = 'the file picker needs the Tauri shell') {
  const dialogs = () => {
    if (!shell) throw new Error(unavailable);
    return shell.dialogs;
  };
  return {
    pickFile: async (options?: PickFileOptions): Promise<string | undefined> => dialogs().pickFile(options),
    pickFolder: async (options?: PickFolderOptions): Promise<string | undefined> => dialogs().pickFolder(options),
    pickSave: async (options?: SavePathOptions): Promise<string | undefined> => dialogs().pickSave(options),
  };
}

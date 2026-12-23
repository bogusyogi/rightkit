/**
 * The automatic backups and the restore check, driven. The engine makes every backup, reads it back and removes an older
 * one; this sets the folder and schedule, asks for a backup or a check, and reports the answer in the app's words. The
 * password and Secret Key for a check are dropped as soon as the call returns.
 */
import { errorText } from "./engine.js";
import { backupForm, parseBackupForm, spendSecrets, type BackupClient, type BackupCounts, type BackupForm, type BackupRun, type BackupStatus } from "./recovery.js";
import { guardRefusal, type RecoveryWords } from "./recoveryController.js";
import type { ViewGuard } from "./records.js";
import { createStore, useController } from "./requestQueue.js";

export interface BackupNote {
  tone: "info" | "warn" | "bad";
  text: string;
}

export interface BackupPanelWords extends RecoveryWords {
  notWholeHours: string;
  notWholeKeep: string;
  saved: string;
  turnedOff: string;
  ran: (items: number, attachments: number) => string;
  missingFiles: (count: number) => string;
  drillDone: string;
}

export interface BackupPanelOptions {
  backup: Pick<BackupClient, "status" | "configure" | "run" | "drill">;
  guard: ViewGuard;
  /** A full folder path, or undefined when the person cancels. `start` is the folder to open in. */
  pickFolder: (start: string | undefined) => Promise<string | undefined>;
  /** A backup file to check, or undefined when the person cancels. */
  pickFile: () => Promise<string | undefined>;
  words: BackupPanelWords;
}

export interface BackupPanelState extends BackupForm {
  status: BackupStatus | undefined;
  busy: boolean;
  notice: BackupNote | undefined;
  ran: BackupRun | undefined;
  drillPath: string;
  drillPassword: string;
  drillSecretKey: string;
  drillBusy: boolean;
  drillNotice: BackupNote | undefined;
  drillResult: BackupCounts | undefined;
}

/** A backup that lacks attached files is a warning, however else it went. */
const outcome = (counts: BackupCounts, done: string, missingFiles: (count: number) => string): BackupNote =>
  counts.attachments_missing > 0
    ? { tone: "warn", text: `${done} ${missingFiles(counts.attachments_missing)}` }
    : { tone: "info", text: done };

export function createBackupPanel({ backup, guard, pickFolder, pickFile, words }: BackupPanelOptions) {
  const store = createStore<BackupPanelState>({
    status: undefined, folder: "", everyHours: "", keep: "", busy: false, notice: undefined, ran: undefined,
    drillPath: "", drillPassword: "", drillSecretKey: "", drillBusy: false, drillNotice: undefined, drillResult: undefined,
  });
  const bad = (text: string): BackupNote => ({ tone: "bad", text });
  const failed = (message: string) => store.set({ notice: bad(message || words.failed) });
  const drop = () => store.set({ drillPassword: "", drillSecretKey: "" });

  /** Reads the status. `fill` also copies the saved settings into the form. */
  const load = async (fill: boolean) => {
    const next = await guard(() => backup.status(), failed);
    if (next) store.set({ status: next, ...(fill ? backupForm(next) : {}) });
  };

  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => void load(true),
    stop: drop,
    load,
    setFolder: (folder: string) => store.set({ folder }),
    setEveryHours: (everyHours: string) => store.set({ everyHours }),
    setKeep: (keep: string) => store.set({ keep }),
    setDrillPath: (drillPath: string) => store.set({ drillPath }),
    setDrillPassword: (drillPassword: string) => store.set({ drillPassword }),
    setDrillSecretKey: (drillSecretKey: string) => store.set({ drillSecretKey }),
    drillReady: () => {
      const { drillPath, drillPassword, drillSecretKey } = store.get();
      return drillPath.trim() !== "" && drillPassword !== "" && drillSecretKey.trim() !== "";
    },
    save: async () => {
      store.set({ notice: undefined });
      const form = parseBackupForm(store.get());
      if ("error" in form) { store.set({ notice: bad(form.error === "every_hours" ? words.notWholeHours : words.notWholeKeep) }); return; }
      store.set({ busy: true });
      const next = await guard(() => backup.configure(form.folder, form.everyHours, form.keep), failed);
      store.set({ busy: false });
      if (!next) return;
      store.set({ status: next, ...backupForm(next), notice: { tone: "info", text: next.configured ? words.saved : words.turnedOff } });
    },
    browseFolder: async () => {
      store.set({ notice: undefined });
      try {
        const picked = await pickFolder(store.get().folder.trim() || undefined);
        if (picked) store.set({ folder: picked });
      } catch (e) {
        failed(errorText(e));
      }
    },
    runNow: async () => {
      store.set({ busy: true, notice: undefined, ran: undefined });
      const made = await guard(() => backup.run(), failed);
      store.set({ busy: false });
      if (made) store.set({ ran: made, notice: outcome(made, words.ran(made.items, made.attachments), words.missingFiles) });
      await load(false);
    },
    browseDrill: async () => {
      store.set({ drillNotice: undefined });
      try {
        const picked = await pickFile();
        if (picked) store.set({ drillPath: picked });
      } catch (e) {
        store.set({ drillNotice: bad(errorText(e) || words.failed) });
      }
    },
    drill: async () => {
      store.set({ drillBusy: true, drillNotice: undefined, drillResult: undefined });
      const { drillPath, drillPassword, drillSecretKey } = store.get();
      const counts = await guardRefusal(
        guard,
        () => spendSecrets(drillPassword, drillSecretKey, (password, secretKey) => backup.drill(drillPath.trim(), password, secretKey), drop),
        words,
        (text) => store.set({ drillNotice: bad(text) }),
      );
      store.set({ drillBusy: false });
      if (counts) store.set({ drillResult: counts, drillNotice: outcome(counts, words.drillDone, words.missingFiles) });
      await load(false);
    },
  };
}

export type BackupPanelController = ReturnType<typeof createBackupPanel>;

export const useBackupPanel = (options: BackupPanelOptions) => useController<BackupPanelState, BackupPanelController>(() => createBackupPanel(options));

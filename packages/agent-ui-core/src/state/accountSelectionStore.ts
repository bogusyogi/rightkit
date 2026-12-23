import { create } from "zustand";
import {
  fetchAccountSelection,
  putProjectDefaultAccount,
  putSessionAccount,
} from "../lib/accounts/accounts.js";
import type { DaemonConfig } from "../lib/types.js";
import { reportFailure, writeStored } from "../lib/failures.js";

export const ACCOUNT_SELECTION_STORAGE_KEY = "cr.accounts.selection.v1";

type Persisted = { chat: Record<string, string>; project: Record<string, string> };

type State = Persisted & {
  setChatAccount: (chatId: string, accountId: string) => void;
  setProjectDefault: (projectId: string, accountId: string) => void;
  selectChatAccount: (
    config: DaemonConfig,
    chatId: string,
    accountId: string,
    options?: { threadStarted?: boolean },
  ) => Promise<void>;
  selectProjectDefault: (
    config: DaemonConfig,
    projectId: string,
    accountId: string,
  ) => Promise<void>;
  syncFromDaemon: (
    config: DaemonConfig,
    chatId: string | null,
    projectId: string | null,
  ) => Promise<void>;
  resolveAccount: (chatId: string | null, projectId: string | null) => string | null;
};

function read(): Persisted {
  try {
    const raw =
      typeof localStorage === "undefined"
        ? null
        : localStorage.getItem(ACCOUNT_SELECTION_STORAGE_KEY);
    if (raw) {
      const p = JSON.parse(raw) as Partial<Persisted>;
      return { chat: p.chat ?? {}, project: p.project ?? {} };
    }
  } catch {
    reportFailure("account_selection_read");
  }
  return { chat: {}, project: {} };
}

function write(p: Persisted) {
  writeStored(ACCOUNT_SELECTION_STORAGE_KEY, JSON.stringify(p));
}

function without(map: Record<string, string>, key: string): Record<string, string> {
  const { [key]: _removed, ...rest } = map;
  return rest;
}

export const useAccountSelectionStore = create<State>((set, get) => ({
  ...read(),
  setChatAccount: (chatId, accountId) =>
    set((s) => {
      const next = { chat: { ...s.chat, [chatId]: accountId }, project: s.project };
      write(next);
      return next;
    }),
  setProjectDefault: (projectId, accountId) =>
    set((s) => {
      const next = { chat: s.chat, project: { ...s.project, [projectId]: accountId } };
      write(next);
      return next;
    }),
  selectChatAccount: async (config, chatId, accountId, options) => {
    await putSessionAccount(config, chatId, accountId, options);
    get().setChatAccount(chatId, accountId);
  },
  selectProjectDefault: async (config, projectId, accountId) => {
    await putProjectDefaultAccount(config, projectId, accountId);
    get().setProjectDefault(projectId, accountId);
  },
  syncFromDaemon: async (config, chatId, projectId) => {
    const selection = await fetchAccountSelection(config, {
      sessionId: chatId,
      project: projectId,
    });
    set((s) => {
      let { chat, project } = s;
      const id = selection.unavailable ? null : selection.accountId;
      if (chatId) {
        chat = selection.source === "session" && id ? { ...chat, [chatId]: id } : without(chat, chatId);
      }
      if (projectId && selection.source === "project" && id) {
        project = { ...project, [projectId]: id };
      }
      const next = { chat, project };
      write(next);
      return next;
    });
  },
  resolveAccount: (chatId, projectId) =>
    (chatId && get().chat[chatId]) || (projectId && get().project[projectId]) || null,
}));

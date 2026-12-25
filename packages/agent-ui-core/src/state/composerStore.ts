import { create } from "zustand";

import type { Attachment } from "../lib/daemon.js";
import { useReferenceStore } from "./referenceStore.js";
import { keptDraft } from "../lib/composer/editorProjection.js";

export type { ComposerMode } from "./composerModeStore.js";
export type ComposerModelKey = "fable-5" | "opus-4.8" | "sonnet-5" | "haiku-4.5";
export type ComposerEffort = "faster" | "balanced" | "deeper" | "smarter";

export type ComposerStoreState = {
  composer: string;
  promptHistory: string[];
  promptHistoryIndex: number | null;
  promptHistoryDraft: string;
  attachments: Attachment[];
  model: ComposerModelKey;
  fastMode: boolean;
  worktree: string;
  effort: ComposerEffort;
  setComposer: (value: string) => void;
  setAttachments: (attachments: Attachment[]) => void;
  addAttachments: (attachments: Attachment[]) => void;
  removeAttachment: (index: number) => void;
  clear: () => void;
  rememberPrompt: (value: string) => void;
  changeComposer: (value: string) => void;
  appendToDraft: (added: string) => void;
  navigateHistory: (direction: -1 | 1) => void;
  setModel: (model: ComposerModelKey) => void;
  setFastMode: (value: boolean) => void;
  setWorktree: (worktree: string) => void;
  setEffort: (effort: ComposerEffort) => void;
};

export const useComposerStore = create<ComposerStoreState>((set, get) => ({
  composer: "",
  promptHistory: [],
  promptHistoryIndex: null,
  promptHistoryDraft: "",
  attachments: [],
  model: "opus-4.8",
  fastMode: false,
  worktree: "",
  effort: "deeper",

  setComposer(value) {
    set({ composer: value });
  },

  setAttachments(attachments) {
    set({ attachments });
  },

  addAttachments(attachments) {
    set((state) => ({ attachments: [...state.attachments, ...attachments] }));
  },

  removeAttachment(index) {
    set((state) => ({ attachments: state.attachments.filter((_, i) => i !== index) }));
  },

  clear() {
    useReferenceStore.getState().clear();
    set({ composer: "", attachments: [], promptHistoryIndex: null, promptHistoryDraft: "" });
  },

  rememberPrompt(value) {
    const prompt = value.trim();
    if (!prompt) return;
    set((state) => ({
      promptHistory: [prompt, ...state.promptHistory.filter((item) => item !== prompt)].slice(
        0,
        50,
      ),
      promptHistoryIndex: null,
      promptHistoryDraft: "",
    }));
  },

  changeComposer(value) {
    if (get().promptHistoryIndex !== null) {
      set({ composer: value, promptHistoryIndex: null, promptHistoryDraft: "" });
    } else {
      set({ composer: value });
    }
  },

  appendToDraft(added) {
    // changeComposer leaves prompt history, so a second append does not add the held draft again.
    get().changeComposer(keptDraft(get(), added));
  },

  navigateHistory(direction) {
    const { promptHistory, promptHistoryIndex, composer, promptHistoryDraft } = get();
    if (promptHistory.length === 0) return;
    if (direction < 0) {
      if (promptHistoryIndex === null) {
        set({ promptHistoryDraft: composer, composer: promptHistory[0], promptHistoryIndex: 0 });
        return;
      }
      const next = Math.min(promptHistoryIndex + 1, promptHistory.length - 1);
      set({ composer: promptHistory[next], promptHistoryIndex: next });
      return;
    }
    if (promptHistoryIndex === null) return;
    const next = promptHistoryIndex - 1;
    if (next < 0) {
      set({ composer: promptHistoryDraft, promptHistoryDraft: "", promptHistoryIndex: null });
      return;
    }
    set({ composer: promptHistory[next], promptHistoryIndex: next });
  },

  setModel(model) {
    if (get().model === model) return;
    set({ model });
  },

  setFastMode(value) {
    set({ fastMode: Boolean(value) });
  },

  setWorktree(worktree) {
    if (get().worktree === worktree) return;
    set({ worktree });
  },

  setEffort(effort) {
    if (get().effort === effort) return;
    set({ effort });
  },
}));

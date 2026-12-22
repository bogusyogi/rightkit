// UI/shell store actions: the undo toast, the generic busy-wrapped runner, theme
// + font pickers, and the hidden-labels toggle.
import { setThemeChoice, setFontChoice } from "../../lib/theme.js";
import { setPref } from "../../lib/preferences.js";
import type { AppState } from "../types.js";
import { UNDO_TOAST_MS } from "../types.js";
import type { StoreSet, StoreGet } from "../mk.js";

type UiActions = Pick<
  AppState,
  "showUndo" | "clearUndo" | "run" | "pickTheme" | "pickFont" | "toggleLabelHidden"
>;

// Module-level timer for the undo toast (lifted out of App so any view can
// trigger the toast without prop-drilling).
let undoTimerId: ReturnType<typeof setTimeout> | undefined;

// Labels of the actions running now, oldest first. `busy` shows the newest, so one that ends
// does not clear the label of another that still runs (a sign-in during a sync).
const running: string[] = [];

export function uiActions(set: StoreSet, get: StoreGet): UiActions {
  return {
    showUndo: (msg, refs, action, changes) => {
      if (undoTimerId) clearTimeout(undoTimerId);
      set({ undo: { msg, refs, action, changes, at: Date.now() } });
      undoTimerId = setTimeout(() => set({ undo: null }), UNDO_TOAST_MS);
    },
    clearUndo: () => {
      if (undoTimerId) clearTimeout(undoTimerId);
      set({ undo: null });
    },
    run: async (label, fn) => {
      const s = get();
      s.setErr(null);
      running.push(label);
      s.setBusy(label);
      try {
        await fn();
        await s.refresh();
        s.setReloadKey((k) => k + 1);
        s.setSearchRun((n) => n + 1);
      } catch (e) {
        s.setErr(String(e));
      } finally {
        running.splice(running.indexOf(label), 1);
        s.setBusy(running.at(-1) ?? null);
      }
    },
    pickTheme: setThemeChoice,
    pickFont: (id) => {
      get().setFontChoice(setFontChoice(id));
    },
    toggleLabelHidden: (id) => {
      get().setHiddenLabels((prev) => {
        const n = new Set(prev);
        if (n.has(id)) n.delete(id);
        else n.add(id);
        setPref("hiddenLabels", [...n]);
        return n;
      });
    },
  };
}

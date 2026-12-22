// Gmail-style keyboard shortcuts on the RightKit shortcut registry. Ignored while typing or
// composing (the registry's typing guard). Binding metadata lives in lib/shortcuts; these hooks
// supply the handlers. Handlers read live state through useAppStore.getState(), so they register
// once and the window listener never rebinds on render.
import { useEffect, useRef, useSyncExternalStore, type RefObject } from "react";
import { chordSteps } from "@rightkit/react-shell";
import { useAppStore, APP_OF } from "../store/index.js";
import { computeListSource, keyOf, type Folder } from "../lib/mail.js";
import type { Thread } from "../lib/ipc.js";
import { actionScope, getListToolbarActions } from "../lib/folderActions.js";
import { mailHost, mailLabels, type AppViewId } from "../lib/host.js";
import {
  APP_SWITCHER_VIEW_BY_ID,
  SHORTCUT_GROUPS,
  applyKeymap,
  getShortcutRegistry,
  saveKeymap,
  shortcutDef,
} from "../lib/shortcuts.js";
import { undoLastAction } from "./mailActions.js";

const GO_FOLDERS: [string, Folder][] = [
  ["goInbox", "inbox"],
  ["goStarred", "starred"],
  ["goSent", "sent"],
  ["goDrafts", "drafts"],
  ["goAllMail", "allmail"],
];

const st = () => useAppStore.getState();
const inboxReady = () => !st().compose && st().view === "inbox";
const lastMsg = () => st().threadMsgs[st().threadMsgs.length - 1];
const ref = (t: Thread) => ({ account_id: t.account_id, thread_id: t.thread_id });
const storeList = () => {
  const s = st();
  return computeListSource(s.threads, s.results, s.query, s.unreadOnly, s.sortMode);
};

export interface MailShortcutOptions {
  /** The search field the "/" and Find keys focus. */
  searchRef: RefObject<HTMLInputElement | null>;
  /** Close compose the way the host's send lifecycle does (useSend().closeCompose). */
  closeCompose: () => void;
  /** The visible thread list. Default: computed from the store. */
  listSource?: Thread[];
  doUndo?: () => void;
}

export function useMailShortcuts(options: MailShortcutOptions) {
  const keymap = useAppStore((s) => s.keymap);
  const live = useRef(options);
  live.current = options;

  useEffect(() => {
    const registry = getShortcutRegistry();
    const L = () => live.current;
    const list = () => L().listSource ?? storeList();
    const focused = () => list()[st().focusIdx];
    // Thread view runs `thread`, list view runs `list`; either may decline (false).
    const byView = (thread?: () => unknown, onList?: () => unknown) => () => {
      const handler = st().openThread ? thread : onList;
      return handler ? handler() : false;
    };
    // The selected list threads when there is a selection, else the focused one.
    const selectedOrFocusedRefs = () => {
      const { selected } = st();
      const t = focused();
      return selected.size > 0
        ? list().filter((x) => selected.has(keyOf(x))).map(ref)
        : t ? [ref(t)] : [];
    };
    const bulkOnList = (action: "archive" | "trash" | "read" | "unread") => () => {
      const refs = selectedOrFocusedRefs();
      if (refs.length > 0) st().runBulk(action, refs);
    };
    const readUnread = (action: "read" | "unread") =>
      byView(() => st().actOnOpen(action), bulkOnList(action));
    const replyTo = (all: boolean) => byView(() => { const m = lastMsg(); if (m) st().openReply(m, all); });

    const defs = [
      shortcutDef("next", byView(() => st().navTo(1), () => st().setFocusIdx((i) => Math.min((i < 0 ? -1 : i) + 1, list().length - 1))), { when: inboxReady }),
      shortcutDef("prev", byView(() => st().navTo(-1), () => st().setFocusIdx((i) => Math.max(i - 1, 0))), { when: inboxReady }),
      shortcutDef("open", byView(undefined, () => { const t = focused(); if (t) st().openThreadView(t); }), { when: inboxReady }),
      shortcutDef("back", byView(() => st().setOpenThread(null)), { when: inboxReady }),
      // Escape closes an open popover first (more menu, then the details card); only then the thread.
      shortcutDef("backEscape", byView(() => {
        const s = st();
        if (s.moreOpenIdx !== null) s.setMoreOpenIdx(null);
        else if (s.detailMsgs.size > 0) s.setDetailMsgs(new Set());
        else s.setOpenThread(null);
      }), { when: inboxReady }),
      shortcutDef("focusSearch", () => L().searchRef.current?.focus(), { when: inboxReady }),
      shortcutDef("help", () => st().setHelpOpen(true), { when: inboxReady }),
      // Ctrl/Cmd+F: in-app find when a thread is open, else focus the mailbox search
      // (suppresses WebView2's native find; EmailFrame attaches a Find-only registry to the iframe document).
      shortcutDef("findInPage", () => {
        if (st().view === "inbox" && st().openThread) st().setFindOpen(true);
        else L().searchRef.current?.focus();
      }, { when: () => !st().compose, allowInInput: true }),
      shortcutDef("archive", byView(() => st().actOnOpen("archive"), bulkOnList("archive")), { when: inboxReady }),
      shortcutDef("trash", byView(() => st().actOnOpen("trash"), bulkOnList("trash")), { when: inboxReady }),
      shortcutDef("spam", byView(() => st().actOnOpen("spam")), { when: inboxReady }),
      shortcutDef("snooze", byView(() => st().setCustomSnoozeOpen(true), () => {
        // In the list: the selection, else the focused thread, and the date picker over it.
        const s = st();
        const scope = actionScope(s.folder, s.query, s.searchHere, s.activeLabel);
        if (!getListToolbarActions(scope).includes("snooze")) return false;
        const t = focused();
        if (s.selected.size === 0) {
          if (!t) return false;
          s.toggleSelect(t);
        }
        s.setListSnoozeOpen(true);
      }), { when: inboxReady }),
      shortcutDef("star", byView(() => st().toggleStar(), () => { const t = focused(); if (t) st().toggleStarRow(t); }), { when: inboxReady }),
      shortcutDef("label", byView(() => st().setLabelPickerOpen(true)), { when: inboxReady }),
      shortcutDef("markRead", readUnread("read"), { when: inboxReady }),
      shortcutDef("markUnread", readUnread("unread"), { when: inboxReady }),
      shortcutDef("select", byView(undefined, () => { const t = focused(); if (t) st().toggleSelect(t); }), { when: inboxReady }),
      shortcutDef("selectAll", () => st().setSelected(new Set(list().map(keyOf))), { when: inboxReady }),
      shortcutDef("selectNone", () => st().setSelected(new Set()), { when: inboxReady }),
      // `z` undoes the last undoable action while the undo toast is live.
      shortcutDef("undo", () => (st().undo ? (L().doUndo ?? undoLastAction)() : false), { when: inboxReady }),
      // Compose is disabled without a connected account, as in the search box.
      shortcutDef("compose", () => st().openCompose(), { when: () => inboxReady() && st().accounts.length > 0 }),
      shortcutDef("reply", replyTo(false), { when: inboxReady }),
      shortcutDef("replyAll", replyTo(true), { when: inboxReady }),
      shortcutDef("forward", byView(() => { const m = [...st().threadMsgs].reverse().find((x) => !x.draft); if (m) st().openForward(m); }), { when: inboxReady }),
      shortcutDef("composeEscape", () => L().closeCompose(), { when: () => !!st().compose, allowInInput: true }),
      ...GO_FOLDERS.map(([id, folder]) =>
        shortcutDef(id, () => {
          st().setFolder(folder);
          st().setActiveLabel(null);
          st().setOpenThread(null);
          st().setQuery("");
        }, { when: inboxReady }),
      ),
    ];
    const unregister = defs.map((d) => registry.register(d));
    const detach = registry.attach();
    return () => {
      detach();
      unregister.forEach((u) => u());
    };
  }, []);

  useEffect(() => {
    applyKeymap(keymap);
  }, [keymap]);
}

/** Whether the host offers this app. Every app when the host was not configured. */
export function offersAppView(app: string): boolean {
  const offered = mailHost().appViews;
  return !offered || offered.includes(app as AppViewId);
}

/** Ctrl/Cmd+1..6 jump between the apps from anywhere; not limited to the inbox. Dispatch is attached
 *  by useMailShortcuts. */
export function useAppSwitcherShortcuts() {
  useEffect(() => {
    const registry = getShortcutRegistry();
    const unregister = Object.entries(APP_SWITCHER_VIEW_BY_ID)
      .filter(([, view]) => offersAppView(APP_OF[view]))
      .map(([id, view]) =>
        registry.register(
          shortcutDef(
            id,
            () => {
              const s = useAppStore.getState();
              s.setOpenThread(null);
              s.setView(view);
            },
            {
              // As the app tabs: every app except Mail needs a connected account.
              when: () => {
                const s = useAppStore.getState();
                return !s.compose && (id === "switchToMail" || s.accounts.length > 0);
              },
              allowInInput: false,
            },
          ),
        ),
      );
    return () => unregister.forEach((u) => u());
  }, []);
}

/** The "?" help overlay: hand `registry` to the shared ShortcutHelp. */
export function useShortcutHelp() {
  const open = useAppStore((s) => s.helpOpen);
  const setHelpOpen = useAppStore((s) => s.setHelpOpen);
  return { open, registry: getShortcutRegistry(), close: () => setHelpOpen(false) };
}

/** The rebind list of a settings screen. Ids, chords and the metadata's own names; no markup. */
export function useShortcutBindings() {
  const keymap = useAppStore((s) => s.keymap);
  const setKeymap = useAppStore((s) => s.setKeymap);
  const registry = getShortcutRegistry();
  useSyncExternalStore(registry.subscribe, registry.version);
  const order = SHORTCUT_GROUPS.map((group) => mailLabels().shortcutGroup(group));
  const groups = registry.groups().sort((a, b) => order.indexOf(a.title) - order.indexOf(b.title));
  const save = (next: Record<string, string>) => {
    setKeymap(next);
    saveKeymap(next);
  };
  return {
    platform: registry.platform,
    groups: groups.map(({ title, items }) => ({
      title,
      items: items.map((entry) => ({
        id: entry.id,
        label: entry.label,
        chord: entry.chords[0],
        steps: chordSteps(entry.chords[0]),
        rebindable: !!entry.rebindable,
        rebound: !!(entry.rebindable && keymap[entry.id]),
      })),
    })),
    /** An empty chord clears the rebind. */
    rebind(id: string, chord: string | null | undefined) {
      const next = { ...keymap };
      if (chord) next[id] = chord;
      else delete next[id];
      save(next);
    },
    reset(id: string) {
      const next = { ...keymap };
      delete next[id];
      save(next);
    },
  };
}

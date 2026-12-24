// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LoadedDocument } from "@rightkit/document-core/documents/types";
import { useDocumentTabs } from "../src/app/useDocumentTabs.js";
import {
  useHtmlSession,
  type HtmlConfirmState,
  type HtmlConflictState,
} from "../src/app/useHtmlSession.js";
import { configureTestNotices } from "./testNotices.js";

configureTestNotices();

const ENTRY = "/site/index.html";
const PAGE = "/site/about.html";
const OTHER = "/site/contact.html";

// The disk: `during` runs while a write is under way, as a user who keeps typing does.
const disk = vi.hoisted(() => ({
  files: new Map<string, string>(),
  during: null as (() => void) | null,
}));
vi.mock("@rightkit/document-core/state/tauriBridge", () => ({
  parseHostError: (error: unknown) => ({ code: null, message: String(error) }),
  fileFingerprint: async () => ({ mtimeMs: 1, size: 1 }),
  readDocument: async (path: string) => ({ content: disk.files.get(path) ?? "", encoding: "UTF-8" }),
  writeDocument: async (path: string, text: string) => {
    const during = disk.during;
    disk.during = null;
    during?.();
    disk.files.set(path, text);
    return { encoding: "UTF-8", sourceSha256: `sha:${text}` };
  },
}));

beforeEach(() => {
  disk.files = new Map([ENTRY, PAGE, OTHER].map((path) => [path, "old"]));
  disk.during = null;
});
afterEach(cleanup);

async function openSite(active = PAGE) {
  const doClose = vi.fn();
  const hook = renderHook(() => {
    const tabs = useDocumentTabs();
    const [htmlConfirm, setHtmlConfirm] = useState<HtmlConfirmState>({
      entryPath: ENTRY,
      mode: "close",
    });
    const [htmlConflict, setHtmlConflict] = useState<HtmlConflictState>(null);
    const session = useHtmlSession({
      ...tabs,
      openDocs: [{ path: ENTRY, content: "old", format: "html" } as LoadedDocument],
      htmlConfirm,
      setHtmlConfirm,
      htmlConflict,
      setHtmlConflict,
      // The entry is written; text typed before the save returns is newer than the file.
      onSave: async (doc) => {
        const during = disk.during;
        disk.during = null;
        during?.();
        return doc.path;
      },
      doClose,
      markSelfSaved: () => {},
      setError: () => {},
    });
    return { tabs, session };
  });
  await act(async () => {
    await hook.result.current.session.ensureHtmlPage(ENTRY, PAGE);
    await hook.result.current.session.ensureHtmlPage(ENTRY, OTHER);
    hook.result.current.session.setHtmlActive(ENTRY, active);
  });
  const type = (path: string, text: string) =>
    hook.result.current.session.setHtmlPageEdited(ENTRY, path, text);
  const typeEntry = (text: string) => hook.result.current.tabs.writeEditsLive(ENTRY, text);
  const edited = (path: string) =>
    hook.result.current.tabs.htmlPagesRef.current[ENTRY]?.[path]?.edited;
  return { hook, doClose, type, typeEntry, edited };
}

describe("closing a site while its page is saved", () => {
  it.each(["htmlSaveCurrent", "htmlSaveAll"] as const)(
    "%s closes the tab when nothing was typed during the save",
    async (save) => {
      const { hook, doClose, type } = await openSite();
      act(() => type(PAGE, "new"));
      await act(async () => hook.result.current.session[save]());
      expect(disk.files.get(PAGE)).toBe("new");
      expect(doClose).toHaveBeenCalledWith(ENTRY);
    },
  );

  it.each(["htmlSaveCurrent", "htmlSaveAll"] as const)(
    "%s keeps the tab and the text typed in the page during the save",
    async (save) => {
      const { hook, doClose, type, edited } = await openSite();
      act(() => type(PAGE, "new"));
      disk.during = () => type(PAGE, "newer");
      await act(async () => hook.result.current.session[save]());
      expect(disk.files.get(PAGE)).toBe("new");
      expect(edited(PAGE)).toBe("newer");
      expect(doClose).not.toHaveBeenCalled();
    },
  );

  it.each(["htmlSaveCurrent", "htmlSaveAll"] as const)(
    "%s keeps the tab when the entry is typed in while its own save finishes",
    async (save) => {
      const quiet = await openSite(ENTRY);
      act(() => quiet.typeEntry("new"));
      await act(async () => quiet.hook.result.current.session[save]());
      expect(quiet.doClose).toHaveBeenCalledWith(ENTRY);

      const busy = await openSite(ENTRY);
      act(() => busy.typeEntry("new"));
      disk.during = () => busy.typeEntry("newer");
      await act(async () => busy.hook.result.current.session[save]());
      expect(busy.doClose).not.toHaveBeenCalled();
    },
  );

  it.each(["htmlSaveCurrent", "htmlSaveAll"] as const)(
    "%s keeps the tab when another page or the entry was typed in during the save",
    async (save) => {
      const first = await openSite();
      act(() => first.type(PAGE, "new"));
      disk.during = () => first.type(OTHER, "typed");
      await act(async () => first.hook.result.current.session[save]());
      expect(first.doClose).not.toHaveBeenCalled();

      const second = await openSite();
      act(() => second.type(PAGE, "newest"));
      disk.during = () => second.typeEntry("typed");
      await act(async () => second.hook.result.current.session[save]());
      expect(second.doClose).not.toHaveBeenCalled();
    },
  );
});

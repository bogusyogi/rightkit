// The compose drawer's behaviour without presentation: From/signature, recipients and their
// suggestions, attachments (local and Drive), snippets, AI rewrite and the schedule field.
// Send, draft and autosave stay in useSend, which outlives the drawer: wire its closeCompose,
// sendCompose, sendComposeArchive and doSaveDraft to your buttons, its scheduleAutosave to the
// `input` event of the element around the From, recipient, subject and body fields, and pass its
// scheduleCompose to schedule.confirm.
import { useEffect, useRef, useState, type DragEvent, type KeyboardEvent } from "react";
import { colorFor, initialOf } from "../lib/mail.js";
import { plainToHtml, replaceSignatureBlock } from "../lib/html.js";
import { ATTACHMENTS_MAX_MB, splitRecipientList } from "../lib/composeSession.js";
import { createSuggestionSearch } from "../lib/suggestionSearch.js";
import { mailLabels } from "../lib/host.js";
import { useAppStore, composeEditorRef } from "../store/index.js";
import {
  searchRecipients,
  expandContactGroup,
  aiRun,
  listDriveFiles,
  driveAttachFile,
  type OutAttachment,
  type ContactGroup,
  type AiAction,
  type DriveFile,
} from "../lib/ipc.js";
import type { ComposeState } from "../store/types.js";
import { persist } from "../store/actions/compose.js";

export type RecipientFieldName = "to" | "cc" | "bcc";

type SuggestionBase = {
  key: string;
  active: boolean;
  /** Wire to pointer enter. */
  highlight(): void;
  /** Wire to mouse down: it prevents the default so the field does not blur first. */
  pick(event?: { preventDefault(): void }): void;
};
export type RecipientSuggestion =
  | (SuggestionBase & { kind: "group"; name: string; memberCount: number })
  | (SuggestionBase & {
      kind: "contact";
      name: string;
      email: string;
      photoUrl: string | null;
      initial: string;
      avatarColor: string;
    });

/** Gmail's own limit for the files of one message. */

function byteSize(a: OutAttachment): number {
  return (a.dataB64.length * 3) / 4;
}

/** The longest Drive listing the picker shows. */
const DRIVE_LIST_LIMIT = 30;

/** The form state shared by useCompose (the packaged view's hook) and useComposeModel. */
export function useComposeForm() {
  const activeAccount = useAppStore((s) => s.activeAccount);
  const contactGroups = useAppStore((s) => s.composeGroups);
  const recipientSug = useAppStore((s) => s.recipientSug);
  const setCompose = useAppStore((s) => s.setCompose);
  const setRecipientSug = useAppStore((s) => s.setRecipientSug);
  const setErr = useAppStore((s) => s.setErr);
  const showUndo = useAppStore((s) => s.showUndo);
  const setSnippetOpen = useAppStore((s) => s.setSnippetOpen);
  const setAiBusy = useAppStore((s) => s.setAiBusy);
  const setAiMenuOpen = useAppStore((s) => s.setAiMenuOpen);
  const [suggestionSearch] = useState(() => createSuggestionSearch<Awaited<ReturnType<typeof searchRecipients>>>(110));
  // Highlighted index in the combined [groups, items] suggestion list.
  const [sugIdx, setSugIdx] = useState(0);
  const [drivePickerOpen, setDrivePickerOpen] = useState(false);
  const [driveFiles, setDriveFiles] = useState<DriveFile[]>([]);
  const [driveQuery, setDriveQuery] = useState("");
  const [drivePath, setDrivePath] = useState<Array<{ id: string | null; name: string }>>(() => [
    { id: null, name: mailLabels().composeDriveRoot },
  ]);
  const [driveLoading, setDriveLoading] = useState(false);

  /** Read a File as bare base64 (strip the data: URL prefix). */
  function fileToB64(file: File): Promise<string> {
    return new Promise((resolve, reject) => {
      const r = new FileReader();
      r.onload = () => {
        const res = String(r.result);
        const comma = res.indexOf(",");
        resolve(comma >= 0 ? res.slice(comma + 1) : res);
      };
      r.onerror = () => reject(r.error);
      r.readAsDataURL(file);
    });
  }
  /** Add picked local files to the compose as base64 attachments (≤20 MB each). */
  async function addComposeAttachments(files: FileList | null) {
    if (!files) return;
    const nonce = useAppStore.getState().compose?.nonce;
    const added: OutAttachment[] = [];
    for (const f of Array.from(files)) {
      if (f.size > 20 * 1024 * 1024) {
        setErr(mailLabels().composeFileTooLarge(f.name, 20));
        continue;
      }
      try {
        added.push({
          filename: f.name,
          mimeType: f.type || "application/octet-stream",
          dataB64: await fileToB64(f),
        });
      } catch {
        setErr(mailLabels().composeFileUnreadable(f.name));
      }
    }
    if (added.length && nonce !== undefined) attachTo(nonce, added);
  }
  /** Attach to the compose the files were picked for, even when it was set aside meanwhile. */
  function attachTo(nonce: number, added: OutAttachment[]): boolean {
    const s = useAppStore.getState();
    const open = s.compose?.nonce === nonce ? s.compose : null;
    const target = open ?? s.minimized.find((d) => d.nonce === nonce);
    if (!target) {
      // Closed, sent or discarded while the file was being read.
      setErr(mailLabels().composeAttachmentMissed(added.map((a) => a.filename).join(", ")));
      return false;
    }
    let total = target.attachments.reduce((sum, a) => sum + byteSize(a), 0);
    const fits = added.filter((a) => {
      if (total + byteSize(a) > ATTACHMENTS_MAX_MB * 1024 * 1024) {
        setErr(mailLabels().composeAttachmentsTooLarge(a.filename, ATTACHMENTS_MAX_MB));
        return false;
      }
      total += byteSize(a);
      return true;
    });
    if (!fits.length) return false;
    const next = { ...target, attachments: [...target.attachments, ...fits] };
    if (open) setCompose(next);
    else {
      s.setMinimized((all) => all.map((d) => (d.nonce === nonce ? next : d)));
      // No editor or autosave watches a draft that is set aside.
      persist(useAppStore.getState, next);
    }
    return true;
  }
  function removeComposeAttachment(idx: number) {
    setCompose((c) => (c ? { ...c, attachments: c.attachments.filter((_, i) => i !== idx) } : c));
  }

  async function loadDrivePicker(folderId = drivePath[drivePath.length - 1]?.id ?? null, query = driveQuery) {
    if (!activeAccount) {
      setErr(mailLabels().composeDriveNeedsAccount);
      return;
    }
    setDriveLoading(true);
    try {
      const listing = await listDriveFiles(
        activeAccount,
        folderId ?? undefined,
        query.trim() || undefined,
      );
      setDriveFiles(listing.files);
    } catch (e) {
      setErr(String(e));
    } finally {
      setDriveLoading(false);
    }
  }

  function openDrivePicker() {
    setDrivePickerOpen((open) => {
      const next = !open;
      if (next) void loadDrivePicker();
      return next;
    });
  }

  function searchDrivePicker() {
    setDrivePath([{ id: null, name: mailLabels().composeDriveRoot }]);
    void loadDrivePicker(null, driveQuery);
  }

  function openDriveFolder(file: DriveFile) {
    if (!file.is_folder) return;
    const nextPath = [...drivePath, { id: file.id, name: file.name }];
    setDriveQuery("");
    setDrivePath(nextPath);
    void loadDrivePicker(file.id, "");
  }

  function backDriveFolder() {
    if (drivePath.length <= 1) return;
    const nextPath = drivePath.slice(0, -1);
    setDrivePath(nextPath);
    setDriveQuery("");
    void loadDrivePicker(nextPath[nextPath.length - 1]?.id ?? null, "");
  }

  function attachDriveFile(file: DriveFile) {
    if (!activeAccount || file.is_folder) return;
    setDriveLoading(true);
    const nonce = useAppStore.getState().compose?.nonce;
    driveAttachFile(activeAccount, file.id, file.mime_type, file.name)
      .then((attachment) => {
        if (nonce !== undefined && attachTo(nonce, [attachment])) {
          showUndo(mailLabels().composeDriveAttached(attachment.filename), [], "");
        }
        setDrivePickerOpen(false);
      })
      .catch((e) => setErr(String(e)))
      .finally(() => setDriveLoading(false));
  }
  // Recipients are looked up in the draft's own account.
  const account = useAppStore((s) => s.compose?.accountId) ?? activeAccount;
  const nonce = useAppStore((s) => s.compose?.nonce);
  const leaving = useRef<number | undefined>(undefined);
  // A list, or a search still under way, ends with the draft it belongs to.
  useEffect(() => () => {
    window.clearTimeout(leaving.current);
    suggestionSearch.cancel();
    setRecipientSug(null);
  }, [nonce, suggestionSearch, setRecipientSug]);
  function closeSuggestions() {
    window.clearTimeout(leaving.current);
    suggestionSearch.cancel();
    setRecipientSug(null);
  }

  /** The field lost the focus. The short delay lets a click on a suggestion land; typing in the next field ends it. */
  function leaveRecipients() {
    window.clearTimeout(leaving.current);
    leaving.current = window.setTimeout(closeSuggestions, 180);
  }

  /** Debounced recipient autocomplete on the last token of a To/Cc/Bcc field. */
  function onRecipientChange(field: RecipientFieldName, value: string) {
    setCompose((c) => (c ? { ...c, [field]: value } : c));
    setSugIdx(0);
    window.clearTimeout(leaving.current);
    if (!account) return;
    const token = (splitRecipientList(value).pop() || "").trim();
    if (token.length < 2) {
      closeSuggestions();
      return;
    }
    const tl = token.toLowerCase();
    const groups = contactGroups.filter((g) => g.name.toLowerCase().includes(tl)).slice(0, 3);
    // Show local group matches immediately so something appears as you type; the
    // contact search fills in on a short debounce (the backend is local-first, so
    // cached contacts come back fast — no need for a long wait).
    if (groups.length) setRecipientSug({ field, items: [], groups });
    suggestionSearch.start(
      () => searchRecipients(account, token),
      (found) => {
        const items = found ?? [];
        setRecipientSug(items.length || groups.length ? { field, items, groups } : null);
      },
    );
  }

  /** Insert a picked recipient, replacing the in-progress last token. */
  function pickRecipient(field: RecipientFieldName, email: string) {
    setCompose((c) => {
      if (!c) return c;
      const parts = splitRecipientList(c[field] as string);
      parts[parts.length - 1] = email;
      return { ...c, [field]: `${parts.join(", ").trim()}, ` };
    });
    closeSuggestions();
  }
  /** Expand a contact group to its members and append them to the field. */
  function pickGroup(field: RecipientFieldName, g: ContactGroup) {
    if (!account) return;
    closeSuggestions();
    const nonce = useAppStore.getState().compose?.nonce;
    expandContactGroup(account, g.resource_name)
      .then((emails) => {
        if (emails.length === 0) {
          setErr(mailLabels().composeGroupEmpty(g.name));
          return;
        }
        // The group goes to the draft it was picked in, wherever that draft now is.
        const add = (c: ComposeState) => {
          if (c.nonce !== nonce) return c;
          const parts = splitRecipientList(c[field] as string);
          parts[parts.length - 1] = emails.join(", ");
          return { ...c, [field]: `${parts.join(", ").trim()}, ` };
        };
        const s = useAppStore.getState();
        const aside = s.minimized.find((d) => d.nonce === nonce);
        if (s.compose?.nonce === nonce) setCompose((c) => (c ? add(c) : c));
        else if (aside) {
          const next = add(aside);
          s.setMinimized((all) => all.map((d) => (d.nonce === nonce ? next : d)));
          persist(useAppStore.getState, next);
        } else {
          setErr(mailLabels().composeGroupNotAdded(g.name));
          return;
        }
        showUndo(mailLabels().composeGroupAdded(emails.length, g.name), [], "");
      })
      .catch((e) => setErr(String(e)));
  }
  /** Keyboard nav for the autocomplete: ↓/↑ move the highlight, Enter picks it,
   *  Esc closes. Only acts when this field's dropdown is open. */
  function onRecipientKeyDown(field: RecipientFieldName, e: KeyboardEvent) {
    if (recipientSug?.field !== field) return;
    const total = recipientSug.groups.length + recipientSug.items.length;
    if (total === 0) return;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setSugIdx((i) => Math.min(total - 1, i + 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setSugIdx((i) => Math.max(0, i - 1));
    } else if (e.key === "Enter" || e.key === "Tab") {
      // Tab/Enter accept the highlighted suggestion (preventDefault stops Tab from
      // jumping to the Cc/Bcc field before the pick lands).
      e.preventDefault();
      const i = Math.min(sugIdx, total - 1);
      if (i < recipientSug.groups.length) pickGroup(field, recipientSug.groups[i]);
      else pickRecipient(field, recipientSug.items[i - recipientSug.groups.length].email);
    } else if (e.key === "Escape") {
      e.preventDefault(); // or the shortcut closes the whole compose
      closeSuggestions();
    }
  }
  /** The open suggestion list of a field, groups first; null when the field has none open. */
  function recipientSuggestions(field: RecipientFieldName): RecipientSuggestion[] | null {
    if (recipientSug?.field !== field) return null;
    const groupCount = recipientSug.groups.length;
    const groups: RecipientSuggestion[] = recipientSug.groups.map((g, gi) => ({
      kind: "group",
      key: g.resource_name,
      name: g.name,
      memberCount: g.member_count,
      active: gi === sugIdx,
      highlight: () => setSugIdx(gi),
      pick: (event) => {
        event?.preventDefault();
        pickGroup(field, g);
      },
    }));
    const contacts: RecipientSuggestion[] = recipientSug.items.map((r, ri) => ({
      kind: "contact",
      key: r.email,
      name: r.name || r.email,
      email: r.email,
      photoUrl: r.photo_url || null,
      initial: initialOf(r.name || r.email),
      avatarColor: colorFor(r.email),
      active: groupCount + ri === sugIdx,
      highlight: () => setSugIdx(groupCount + ri),
      pick: (event) => {
        event?.preventDefault();
        pickRecipient(field, r.email);
      },
    }));
    return [...groups, ...contacts];
  }
  /** Insert a snippet's text into the compose editor. */
  function insertSnippet(s: { name: string; body: string }) {
    setSnippetOpen(false);
    composeEditorRef.current?.insertHTML(plainToHtml(s.body));
  }
  /** Run a BYOK AI rewrite over the editor's current text. */
  function runComposeAi(action: AiAction) {
    const text = composeEditorRef.current?.getText().trim() ?? "";
    if (!text) return;
    setAiBusy(true);
    setAiMenuOpen(false);
    const nonce = useAppStore.getState().compose?.nonce;
    const before = composeEditorRef.current?.getHTML();
    aiRun(action, text)
      .then((out) => {
        // A rewrite replaces the whole body, so it only goes to the text it was made from.
        if (useAppStore.getState().compose?.nonce !== nonce || composeEditorRef.current?.getHTML() !== before) setErr(mailLabels().composeAiNotApplied);
        else composeEditorRef.current?.setHTML(plainToHtml(out));
      })
      .catch((e) => setErr(String(e)))
      .finally(() => setAiBusy(false));
  }

  return {
    addComposeAttachments,
    attachDriveFile,
    backDriveFolder,
    driveFiles,
    driveLoading,
    drivePath,
    drivePickerOpen,
    driveQuery,
    openDriveFolder,
    openDrivePicker,
    removeComposeAttachment,
    searchDrivePicker,
    setDrivePickerOpen,
    setDriveQuery,
    onRecipientChange,
    onRecipientKeyDown,
    leaveRecipients,
    recipientSuggestions,
    insertSnippet,
    runComposeAi,
  };
}

/** The drafts set aside: what to call each and how to bring it back. */
export function useComposeDrafts() {
  const minimized = useAppStore((s) => s.minimized);
  const restore = useAppStore((s) => s.restoreCompose);
  return minimized.map((d) => ({
    nonce: d.nonce,
    subject: d.subject,
    to: d.to,
    /** The subject, else the recipients; empty when neither is set. The host words the fallback. */
    label: d.subject.trim() || d.to.trim(),
    restore: () => restore(d.nonce),
  }));
}

/** Everything a compose screen needs. `draft` is null while no compose is open. */
export function useComposeModel() {
  const form = useComposeForm();
  const activeAccount = useAppStore((s) => s.activeAccount);
  const aiBusy = useAppStore((s) => s.aiBusy);
  const aiMenuOpen = useAppStore((s) => s.aiMenuOpen);
  const aliases = useAppStore((s) => s.aliases);
  const compose = useAppStore((s) => s.compose);
  const scheduleAt = useAppStore((s) => s.scheduleAt);
  const scheduleOpen = useAppStore((s) => s.scheduleOpen);
  const sending = useAppStore((s) => s.sending);
  const setAiMenuOpen = useAppStore((s) => s.setAiMenuOpen);
  const setCompose = useAppStore((s) => s.setCompose);
  const setErr = useAppStore((s) => s.setErr);
  const setScheduleAt = useAppStore((s) => s.setScheduleAt);
  const setScheduleOpen = useAppStore((s) => s.setScheduleOpen);
  const setSnippetOpen = useAppStore((s) => s.setSnippetOpen);
  const sigFor = useAppStore((s) => s.sigFor);
  const showPro = useAppStore((s) => s.showPro);
  const snippetOpen = useAppStore((s) => s.snippetOpen);
  const snippets = useAppStore((s) => s.snippets);

  const fromOptions = (
    aliases.length ? aliases : [{ email: compose?.accountId ?? activeAccount ?? "", name: "", is_default: true }]
  ).map((a) => ({ value: a.email, label: a.name ? `${a.name} <${a.email}>` : a.email }));

  /** Change the sending identity, swapping the signature block in the body. */
  function setFrom(newFrom: string) {
    if (!compose) return;
    const oldSig = sigFor(compose.from, compose.accountId);
    const newSig = sigFor(newFrom, compose.accountId);
    const editor = composeEditorRef.current;
    if (editor && oldSig !== newSig) {
      const html = editor.getHTML();
      // Only the signature block changes; with none before, it goes above the forwarded or quoted text.
      // If the old block cannot be found the body stays as written.
      const words = mailLabels();
      const next = replaceSignatureBlock(
        html,
        oldSig,
        newSig,
        [words.forwardMarker, "---------- Forwarded message"],
        words.replyQuoteHeader,
      );
      if (next !== null) editor.setHTML(next);
    }
    setCompose({ ...compose, from: newFrom });
  }

  const aiAction = (id: AiAction, label: string) => ({ id, label, run: () => form.runComposeAi(id) });
  const labels = mailLabels();

  // Files dragged in from the desktop attach, wherever on the drawer they land.
  const takeFiles = (e: DragEvent) => {
    if (!e.dataTransfer.types.includes("Files")) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.type === "drop") form.addComposeAttachments(e.dataTransfer.files);
  };

  return {
    draft: compose,
    fromOptions,
    setFrom,
    showCcBcc() {
      if (compose) setCompose({ ...compose, showCc: true });
    },
    setSubject(subject: string) {
      if (compose) setCompose({ ...compose, subject });
    },
    /** Key your editor component by `key`, start it from `initialHtml` and hand it `ref`. */
    editor: {
      key: compose?.nonce,
      initialHtml: compose ? (compose.bodyHtml ?? plainToHtml(compose.body)) : "",
      ref: composeEditorRef,
    },
    attachments: compose?.attachments ?? [],
    addAttachments: form.addComposeAttachments,
    /** Wire to a file input's change event: attaches the picked files and empties the input, so the same file can be picked again. */
    onFilesPicked(event: { currentTarget: { files: FileList | null; value: string } }) {
      // The list is copied before the first await, so emptying the input does not lose it.
      void form.addComposeAttachments(event.currentTarget.files);
      event.currentTarget.value = "";
    },
    /** Spread on the drawer's root element: a file dropped anywhere on it attaches. */
    dropProps: { onDragOverCapture: takeFiles, onDropCapture: takeFiles },
    removeAttachment: form.removeComposeAttachment,
    recipients: {
      change: form.onRecipientChange,
      keyDown: form.onRecipientKeyDown,
      /** Closes the list after a short delay, so a click on a suggestion still lands. */
      blur: form.leaveRecipients,
      suggestions: form.recipientSuggestions,
    },
    sending,
    canSendArchive: !!compose?.threadId,
    ai: {
      available: showPro,
      busy: aiBusy,
      open: aiMenuOpen,
      toggle: () => setAiMenuOpen((o) => !o),
      close: () => setAiMenuOpen(false),
      items: [
        aiAction("proofread", labels.composeAiProofread),
        aiAction("shorter", labels.composeAiShorter),
        aiAction("warmer", labels.composeAiWarmer),
        aiAction("more_direct", labels.composeAiMoreDirect),
      ],
    },
    snippets: {
      open: snippetOpen,
      toggle: () => setSnippetOpen((o) => !o),
      close: () => setSnippetOpen(false),
      items: snippets.map((sn, i) => ({ id: String(i), label: sn.name, run: () => form.insertSnippet(sn) })),
    },
    schedule: {
      open: scheduleOpen,
      toggle: () => setScheduleOpen((o) => !o),
      /** The value of a `datetime-local` input. */
      at: scheduleAt,
      setAt: (value: string) => setScheduleAt(value),
      confirm(schedule: (whenMs: number) => void) {
        if (scheduleAt) schedule(new Date(scheduleAt).getTime());
        else setErr(mailLabels().composeScheduleNeedsTime);
      },
    },
    drive: {
      open: form.drivePickerOpen,
      toggle: form.openDrivePicker,
      close: () => form.setDrivePickerOpen(false),
      title: form.drivePath[form.drivePath.length - 1]?.name ?? labels.composeDriveRoot,
      canGoBack: !(form.drivePath.length <= 1 || form.driveLoading),
      back: form.backDriveFolder,
      query: form.driveQuery,
      setQuery: form.setDriveQuery,
      search: form.searchDrivePicker,
      /** Wire to the search box's key down: Enter searches. */
      queryKeyDown(event: { key: string }) {
        if (event.key === "Enter") form.searchDrivePicker();
      },
      loading: form.driveLoading,
      files: form.driveFiles.slice(0, DRIVE_LIST_LIMIT),
      /** Open a folder, or attach a file. */
      select(file: DriveFile) {
        if (file.is_folder) form.openDriveFolder(file);
        else form.attachDriveFile(file);
      },
    },
  };
}

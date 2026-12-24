// What keeps typed text safe: snapshots of the live compose, its copy in the encrypted database and
// its Gmail draft. Writes of one compose run in order, so a slow save never creates a second Gmail
// draft and a late one never brings a discarded draft back. Nothing here uses web storage or files.
import { composeEditorRef } from "../store/editorRef.js";
import type { ComposeState, SendHold } from "../store/types.js";
import { sanitizeHtml } from "./html.js";
import {
  type SendReq,
  saveDraft,
  putLocalDraft,
  deleteLocalDraft,
  discardGmailDraft,
} from "./ipc.js";

const baselines = new Map<number, string>(); // what each compose opened with
const gmailIds = new Map<number, string>();
const gmailSaved = new Map<number, string>();
const localSaved = new Map<number, string>();
const localQueue = new Map<number, Promise<unknown>>();
const gmailQueue = new Map<number, Promise<unknown>>();
const frozen = new Set<number>(); // sent, scheduled, discarded or closed: no further writes
const waiting = new Map<number, { draft: ComposeState; done?: Promise<boolean> }>(); // local write not yet begun
const background = new Set<Promise<unknown>>(); // saves a quit waits for
const warned = new Set<number>(); // composes whose failed local write was already reported
let saveFailedListener: ((textKept: boolean) => void) | null = null;
let editorNonce: number | null = null;
let editListener: (() => void) | null = null;

function queued<T>(queue: Map<number, Promise<unknown>>, nonce: number, run: () => Promise<T>): Promise<T> {
  const next = (queue.get(nonce) ?? Promise.resolve()).then(run, run);
  queue.set(nonce, next.catch(() => {}));
  return next;
}

function fingerprint(c: ComposeState): string {
  return JSON.stringify([
    c.to,
    c.cc,
    c.bcc,
    c.subject,
    c.from,
    c.bodyHtml ?? c.body,
    c.attachments.map((a) => [a.filename, a.dataB64.length]),
  ]);
}

/** A short mark of a long fingerprint, so the local draft can carry what Gmail holds. */
function mark(c: ComposeState): string {
  const text = fingerprint(c);
  let a = 0x811c9dc5;
  let b = 0x01000193;
  for (let i = 0; i < text.length; i += 1) {
    a = Math.imul(a ^ text.charCodeAt(i), 0x01000193);
    b = Math.imul(b ^ text.charCodeAt(i), 0x85ebca6b);
  }
  return `${text.length}.${(a >>> 0).toString(36)}.${(b >>> 0).toString(36)}`;
}

/** The files on one message can total this much. */
export const ATTACHMENTS_MAX_MB = 25;

/** The editor of `c` exists and holds `html`. */
export function editorReady(c: ComposeState, html: string): void {
  editorNonce = c.nonce;
  // The editor may rewrite the markup it is given; a draft Gmail already holds stays unchanged.
  if (gmailSaved.get(c.nonce) === mark(c)) gmailSaved.set(c.nonce, mark({ ...c, bodyHtml: html }));
  if (!baselines.has(c.nonce)) baselines.set(c.nonce, fingerprint({ ...c, bodyHtml: html }));
}

export function editorHasOpened(nonce: number): boolean {
  return baselines.has(nonce);
}

/** Every local write under way has finished. */
export async function flushLocal(): Promise<void> {
  await Promise.all(localQueue.values());
}

/** Stop writing this compose, and wait for a write that has already begun. */
export async function freezeSettled(nonce: number): Promise<void> {
  freeze(nonce);
  await localQueue.get(nonce);
}

/** The editor is about to go: its content is no longer read. */
export function releaseEditor(): void {
  editorNonce = null;
}

/** Called for every change of the editor's content, typed or not (paste, snippet, rewrite). */
export function onComposeEdited(listener: () => void): () => void {
  editListener = listener;
  return () => {
    if (editListener === listener) editListener = null;
  };
}

export function composeEdited(): void {
  editListener?.();
}

/** The compose with the body as the editor holds it now. */
export function snapshot(c: ComposeState): ComposeState {
  const html = editorNonce === c.nonce ? composeEditorRef.current?.getHTML() : undefined;
  return html ? { ...c, bodyHtml: html } : c;
}

/** Whether closing this compose would lose something its writer put there. */
export function hasContent(c: ComposeState): boolean {
  if (c.keep) return true;
  const opened = baselines.get(c.nonce);
  if (opened !== undefined) return fingerprint(c) !== opened;
  const text = (c.bodyHtml ?? c.body).replace(/<[^>]*>/g, "").trim();
  return !!(c.to || c.cc || c.bcc || c.subject || c.attachments.length || text);
}

export function toSendReq(
  c: ComposeState,
  accountId: string,
  aliases: Array<{ email: string; name: string }>,
): SendReq {
  const alias = aliases.find((a) => a.email === c.from);
  return {
    accountId,
    from: alias && alias.name ? `${alias.name} <${alias.email}>` : c.from,
    to: trimmedParts(c.to).join(", "),
    cc: trimmedParts(c.cc).join(", "),
    bcc: trimmedParts(c.bcc).join(", "),
    subject: c.subject,
    body: c.bodyHtml === undefined ? c.body : sanitizeHtml(c.bodyHtml),
    isHtml: c.bodyHtml !== undefined,
    threadId: c.threadId,
    inReplyTo: c.inReplyTo,
    attachments: c.attachments,
  };
}

/** Hear of a local write that failed; `textKept` when everything but the files was written. */
export function onLocalSaveFailed(listener: (textKept: boolean) => void): () => void {
  saveFailedListener = listener;
  return () => {
    if (saveFailedListener === listener) saveFailedListener = null;
  };
}

/** Write the compose to the encrypted database; false when nothing of it could be written. At most
 *  one write per compose waits: a newer snapshot takes its place. */
export function saveLocal(c: ComposeState): Promise<boolean> {
  const held = waiting.get(c.nonce);
  if (held?.done) {
    held.draft = c;
    return held.done;
  }
  const slot: { draft: ComposeState; done?: Promise<boolean> } = { draft: c };
  waiting.set(c.nonce, slot);
  slot.done = queued(localQueue, c.nonce, async () => {
    if (waiting.get(c.nonce) === slot) waiting.delete(c.nonce);
    if (frozen.has(c.nonce)) return true;
    const draft = {
      ...slot.draft,
      keep: true,
      gmailDraftId: gmailIds.get(c.nonce) ?? slot.draft.gmailDraftId,
      gmailSynced: gmailSaved.get(c.nonce) ?? slot.draft.gmailSynced,
    };
    const stamp = `${draft.gmailDraftId}|${draft.gmailSynced}|${draft.hold?.until ?? ""}|${fingerprint(draft)}`;
    if (localSaved.get(c.nonce) === stamp) return true;
    const put = (d: ComposeState) =>
      putLocalDraft(d.accountId, String(d.nonce), JSON.stringify(d)).then(
        () => true,
        () => false,
      );
    if (await put(draft)) {
      localSaved.set(c.nonce, stamp);
      warned.delete(c.nonce);
      return true;
    }
    // Too large or refused: the text alone must still survive, and never goes out without its files.
    const textKept = draft.attachments.length > 0 && (await put({ ...draft, attachments: [], hold: undefined }));
    localSaved.delete(c.nonce);
    if (!warned.has(c.nonce)) {
      warned.add(c.nonce);
      saveFailedListener?.(textKept);
    }
    return textKept;
  });
  return slot.done;
}

/** A save, with what follows it, that a quit waits for. */
export function track<T>(work: Promise<T>): Promise<T> {
  const tracked: Promise<unknown> = work.catch(() => {}).finally(() => background.delete(tracked));
  background.add(tracked);
  return work;
}

/** Wait for the saves under way, at most `limitMs`: a quit must not hang on the network. */
export async function settleSaves(limitMs: number): Promise<void> {
  let timer: number | undefined;
  await Promise.race([
    Promise.allSettled([...background, ...gmailQueue.values()]),
    new Promise<void>((resolve) => {
      timer = window.setTimeout(resolve, limitMs);
    }),
  ]);
  window.clearTimeout(timer);
}

/** Create or update the compose's Gmail draft and return its id. */
export function saveGmail(c: ComposeState, req: SendReq): Promise<string | null> {
  return queued(gmailQueue, c.nonce, async () => {
    const id = gmailIds.get(c.nonce) ?? c.gmailDraftId;
    if (frozen.has(c.nonce) || (id && gmailSaved.get(c.nonce) === mark(c))) return id;
    const next = await saveDraft(req, id);
    gmailIds.set(c.nonce, next);
    gmailSaved.set(c.nonce, mark(c));
    return next;
  });
}

/** The compose's Gmail draft id, once every save under way has finished. */
export async function gmailDraftIdOf(c: ComposeState): Promise<string | null> {
  await gmailQueue.get(c.nonce);
  return gmailIds.get(c.nonce) ?? c.gmailDraftId;
}

export function freeze(nonce: number): void {
  frozen.add(nonce);
}

/** A send or close that did not happen: the compose is written again. */
export function thaw(nonce: number): void {
  frozen.delete(nonce);
  localSaved.delete(nonce);
}

/** Stop writing this compose and remove its local copy. */
export function dropLocal(c: ComposeState): Promise<void> {
  freeze(c.nonce);
  waiting.delete(c.nonce);
  return queued(localQueue, c.nonce, () => deleteLocalDraft(c.accountId, String(c.nonce)).catch(() => {}));
}

/** The explicit Discard: the local copy and the Gmail draft both go. */
export async function discard(c: ComposeState): Promise<void> {
  await dropLocal(c);
  const id = await gmailDraftIdOf(c);
  if (id) await discardGmailDraft(c.accountId, id);
}

/** A locally kept draft as it was written; null when it cannot be read. */
export function parseLocalDraft(text: string): ComposeState | null {
  try {
    const d = JSON.parse(text) as ComposeState;
    const strings = [d.accountId, d.from, d.to, d.cc, d.bcc, d.subject, d.body];
    if (typeof d.nonce !== "number" || !Array.isArray(d.attachments)) return null;
    if (!strings.every((s) => typeof s === "string")) return null;
    // What Gmail held when this was written: an unchanged draft is not written over a newer one.
    if (d.gmailSynced && !gmailSaved.has(d.nonce)) gmailSaved.set(d.nonce, d.gmailSynced);
    return { ...d, keep: true };
  } catch {
    return null;
  }
}

/** A stored draft apart from its hold; a hold that cannot be read leaves an ordinary draft. */
export function splitHold(stored: ComposeState): { draft: ComposeState; hold: SendHold | null } {
  const { hold, ...draft } = stored;
  const ok = !!hold && Number.isFinite(hold.until) && !!hold.from && !!hold.accountId;
  return { draft, hold: ok ? hold : null };
}

/** A recipient list cut at its commas and semicolons, the last part being what is still typed. One
 *  inside a quoted name or angle brackets does not cut; the engine reads commas the same way. */
export function splitRecipientList(list: string): string[] {
  const parts: string[] = [];
  let quoted = false;
  let angle = false;
  let start = 0;
  for (let i = 0; i < list.length; i += 1) {
    const ch = list[i];
    if (quoted && ch === "\\") i += 1;
    else if (ch === '"') quoted = !quoted;
    else if (quoted) continue;
    else if (ch === "<") angle = true;
    else if (ch === ">") angle = false;
    else if (!angle && (ch === "," || ch === ";")) {
      parts.push(list.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(list.slice(start));
  return parts;
}

/** Whether `text` ends outside a quoted name and angle brackets. */
export function entryIsClosed(text: string): boolean {
  return splitRecipientList(`${text},`).length > splitRecipientList(text).length;
}

function trimmedParts(list: string): string[] {
  return splitRecipientList(list)
    .map((e) => e.trim())
    .filter(Boolean);
}

/** The entries of a recipient list. With a quote that never closes, every separator cuts. */
export function recipientEntries(list: string): string[] {
  return entryIsClosed(list) ? trimmedParts(list) : list.split(/[,;]/).map((e) => e.trim()).filter(Boolean);
}

/** The address of one recipient entry: what its angle brackets hold, else the whole entry. */
export function entryAddress(entry: string): string {
  return /<([^<>]*)>$/.exec(entry)?.[1] ?? entry;
}

/** The first entry of a recipient list that holds no usable address. The engine checks the same
 *  before a send. */
export function invalidRecipient(list: string): string | null {
  for (const entry of trimmedParts(list)) {
    const address = entryAddress(entry);
    // An open quote would hide the recipients after it.
    if (!entryIsClosed(entry)) return entry;
    if (!/^[^\s@<>(),;:"\\[\]]+@[^\s@<>(),;:"\\[\]]+\.[^\s@<>(),;:"\\[\].]+$/.test(address)) return entry;
  }
  return null;
}

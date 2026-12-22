// Compose store actions: signature resolution, alias/contact-group warm-up, and
// opening the compose drawer for a new message, reply, reply-all, or forward.
import { htmlToText, isHtmlSignature, plainToHtml, signatureHtml } from "../../lib/html.js";
import { dropLocal, hasContent, releaseEditor, saveGmail, saveLocal, snapshot, toSendReq, track } from "../../lib/composeSession.js";
import { mailLabels } from "../../lib/host.js";
import {
  getSignature,
  listAliases,
  warmPeopleCache,
  listContactGroups,
  type ThreadMessage,
} from "../../lib/ipc.js";
import type { AppState, ComposeState } from "../types.js";
import type { StoreGet } from "../mk.js";

type ComposeActions = Pick<
  AppState,
  | "sigFor"
  | "loadAliases"
  | "openCompose"
  | "openComposeTo"
  | "openReply"
  | "openForward"
  | "openDraft"
  | "minimizeCompose"
  | "restoreCompose"
>;

/** A compose body of `before`, the signature block, `after`. An HTML signature also needs the
 *  body as HTML; the plain text stays as the fallback. */
function seeded(before: string, signature: string, after: string): Partial<ComposeState> {
  const body = `${before}${signature ? `-- \n${signature}` : ""}${after}`;
  if (!signature || !isHtmlSignature(signature)) return { body };
  return { body, bodyHtml: `${plainToHtml(before)}-- <br>${signatureHtml(signature)}${plainToHtml(after)}` };
}

/** Record a finished Gmail save on the draft wherever it now is, and write its current version
 *  (never the one that was sent to Gmail: it may have been edited since). */
export function recordSaved(get: StoreGet, nonce: number, gmailDraftId: string | null): Promise<unknown> {
  const note = (c: ComposeState) =>
    c.nonce === nonce && c.gmailDraftId !== gmailDraftId ? { ...c, gmailDraftId, keep: true } : c;
  get().setCompose((c) => (c ? note(c) : c));
  if (get().minimized.some((d) => d.nonce === nonce)) get().setMinimized((all) => all.map(note));
  const { compose, minimized } = get();
  const now = compose?.nonce === nonce ? snapshot(compose) : minimized.find((d) => d.nonce === nonce);
  return now?.keep ? saveLocal(now) : Promise.resolve();
}

/** Save a draft that is no longer on screen, locally and at Gmail. */
export function persist(get: StoreGet, draft: ComposeState): void {
  void saveLocal(draft);
  void track(
    saveGmail(draft, toSendReq(draft, draft.accountId, get().aliases)).then((id) =>
      recordSaved(get, draft.nonce, id),
    ),
  ).catch(() => {
    /* the local copy holds the text */
  });
}

/** Set the open compose aside: kept as a draft when it holds something, dropped when not. */
function stash(get: StoreGet): void {
  const open = get().compose;
  if (!open) return;
  const draft = snapshot(open);
  releaseEditor();
  if (!hasContent(draft)) {
    void dropLocal(draft);
    return;
  }
  const kept = { ...draft, keep: true };
  get().setMinimized((all) => [...all.filter((d) => d.nonce !== kept.nonce), kept]);
  persist(get, kept);
}

function quoteBody(m: ThreadMessage): string {
  const when = new Date(m.internal_date).toLocaleString();
  const who = m.from_name || m.from_addr;
  const text = (m.is_html ? htmlToText(m.body) : m.body).trim();
  const quoted = text
    .split("\n")
    .map((l) => `> ${l}`)
    .join("\n");
  return `${mailLabels().replyQuoteHeader(when, who)}\n${quoted}`;
}

function baseCompose(accountId: string, overrides: Partial<ComposeState>): ComposeState {
  return {
    accountId,
    from: accountId,
    to: "",
    cc: "",
    bcc: "",
    subject: "",
    body: "",
    threadId: null,
    inReplyTo: null,
    showCc: false,
    nonce: Date.now(),
    attachments: [],
    gmailDraftId: null,
    ...overrides,
  };
}

type SignatureState = Pick<AppState, "activeAccount" | "signature" | "accountSigs" | "aliasSigs">;

export async function resolveComposeSignature(
  state: SignatureState,
  from: string,
  accountId: string,
  fetchSignature: (accountId: string) => Promise<string> = getSignature,
): Promise<string> {
  const cached =
    state.aliasSigs[from] ??
    state.accountSigs[from] ??
    state.accountSigs[accountId];
  if (cached !== undefined) return cached;
  if (accountId === state.activeAccount) return state.signature;
  return fetchSignature(accountId);
}

export function composeActions(get: StoreGet): ComposeActions {
  const signatureLoads = new Map<string, Promise<string>>();

  const loadAccountSignature = (accountId: string): Promise<string> => {
    const existing = get().accountSigs[accountId];
    if (existing !== undefined) return Promise.resolve(existing);

    const inFlight = signatureLoads.get(accountId);
    if (inFlight) return inFlight;

    const promise = getSignature(accountId)
      .then((sig) => {
        const s = get();
        s.setAccountSigs((prev) => ({ ...prev, [accountId]: sig }));
        if (accountId === get().activeAccount) s.setSignatureState(sig);
        return sig;
      })
      .catch(() => {
        const s = get();
        s.setAccountSigs((prev) => ({ ...prev, [accountId]: "" }));
        if (accountId === get().activeAccount) s.setSignatureState("");
        return "";
      })
      .finally(() => signatureLoads.delete(accountId));

    signatureLoads.set(accountId, promise);
    return promise;
  };

  return {
    sigFor: (from, accountId) => {
      const s = get();
      const targetAccount = accountId || s.activeAccount || from;
      return (
        s.aliasSigs[from] ??
        s.accountSigs[from] ??
        s.accountSigs[targetAccount] ??
        (targetAccount === s.activeAccount ? s.signature : "")
      );
    },
    loadAliases: (accountId) => {
      const { activeAccount, setAliases, setContactGroups } = get();
      const target = accountId || activeAccount;
      if (!target) return;
      listAliases(target).then(setAliases).catch(() => setAliases([]));
      warmPeopleCache(target).catch(() => {});
      listContactGroups(target).then(setContactGroups).catch(() => setContactGroups([]));
      loadAccountSignature(target).catch(() => {});
    },
    openDraft: (next) => {
      if (get().compose?.nonce !== next.nonce) stash(get);
      get().setCompose(next);
    },
    minimizeCompose: () => {
      stash(get);
      get().setCompose(null);
    },
    restoreCompose: (nonce) => {
      const draft = get().minimized.find((d) => d.nonce === nonce);
      if (!draft) return;
      get().setMinimized((all) => all.filter((d) => d.nonce !== nonce));
      get().openDraft(draft);
    },
    openCompose: () => {
      const s = get();
      if (!s.activeAccount) return;
      s.loadAliases();
      const from = s.defaultAlias || s.activeAccount;
      const sig = s.sigFor(from, s.activeAccount);
      s.openDraft(baseCompose(s.activeAccount, {
        from,
        ...(sig ? seeded("\n\n", sig, "") : {}),
      }));
    },
    openComposeTo: (to, subject, body) => {
      const s = get();
      if (!s.activeAccount) return;
      s.loadAliases();
      const sigv = s.sigFor(s.activeAccount, s.activeAccount);
      // A mailto: link is untrusted: no line break or other control character reaches a header.
      const oneLine = (v: string) => v.replace(/\p{Cc}+/gu, " ").trim();
      s.openDraft(baseCompose(s.activeAccount, {
        to: oneLine(to),
        subject: oneLine(subject),
        ...(sigv ? seeded(body ? `${body}\n\n` : "\n\n", sigv, "") : { body }),
      }));
    },
    openReply: async (m, all) => {
      const s = get();
      if (!s.openThread) return;
      const thread = s.openThread;
      const accountId = thread.account_id;
      s.loadAliases(accountId);
      const to = (m.reply_to && m.reply_to.trim()) || m.from_addr;
      const subj = /^re:/i.test(thread.subject)
        ? thread.subject
        : mailLabels().replySubject(thread.subject);
      const cc = all ? [m.to_addrs, m.cc_addrs].filter((x) => x && x.trim()).join(", ") : "";
      const sigv = await resolveComposeSignature(get(), accountId, accountId, loadAccountSignature);
      const currentThread = get().openThread;
      if (!currentThread || currentThread.thread_id !== thread.thread_id || currentThread.account_id !== accountId) {
        return;
      }
      get().openDraft(baseCompose(accountId, {
        to,
        cc,
        subject: subj,
        ...seeded("\n\n", sigv, `${sigv ? "\n\n" : "\n"}${quoteBody(m)}`),
        threadId: thread.thread_id,
        inReplyTo: m.message_id,
        showCc: !!cc,
      }));
    },
    openForward: async (m) => {
      const s = get();
      if (!s.openThread) return;
      const thread = s.openThread;
      const accountId = thread.account_id;
      s.loadAliases(accountId);
      const subj = /^fwd:/i.test(thread.subject)
        ? thread.subject
        : mailLabels().forwardSubject(thread.subject);
      const text = (m.is_html ? htmlToText(m.body) : m.body).trim();
      const date = new Date(m.internal_date).toLocaleString();
      const hdr =
        `${mailLabels().forwardMarker}\n` +
        `${mailLabels().forwardFields(m.from_name, m.from_addr, date, thread.subject, m.to_addrs)}\n\n`;
      const sigv = await resolveComposeSignature(get(), accountId, accountId, loadAccountSignature);
      const currentThread = get().openThread;
      if (!currentThread || currentThread.thread_id !== thread.thread_id || currentThread.account_id !== accountId) {
        return;
      }
      get().openDraft(baseCompose(accountId, {
        subject: subj,
        ...seeded("\n\n", sigv, `${sigv ? "\n\n" : ""}${hdr}${text}`),
      }));
    },
  };
}

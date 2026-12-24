// Compose store actions: signature resolution, alias/contact-group warm-up, and
// opening the compose drawer for a new message, reply, reply-all, or forward.
import { htmlToText, isHtmlSignature, plainToHtml, signatureHtml } from "../../lib/html.js";
import { ATTACHMENTS_MAX_MB, dropLocal, entryAddress, hasContent, recipientEntries, releaseEditor, saveGmail, saveLocal, snapshot, toSendReq, track } from "../../lib/composeSession.js";
import { mailLabels } from "../../lib/host.js";
import {
  getSignature,
  listAliases,
  listAttachments,
  previewAttachment,
  warmPeopleCache,
  listContactGroups,
  type OutAttachment,
  type SendAsInfo,
  type ThreadMessage,
} from "../../lib/ipc.js";
import type { AppState, ComposeState } from "../types.js";
import type { StoreGet } from "../mk.js";

type ComposeActions = Pick<
  AppState,
  | "sigFor"
  | "loadAliases"
  | "loadSendAs"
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

/** How long a failed send-as load is remembered before the network is asked again. */
const SEND_AS_RETRY_MS = 30_000;

/** Who a reply-all goes to: the account's own addresses and repeats are dropped, and Cc holds
 *  nothing already in To. An own address stays only when nobody else is there. */
function replyAllRecipients(to: string, cc: string, isOwn: (address: string) => boolean) {
  const seen = new Set<string>();
  const others = (list: string) =>
    recipientEntries(list).filter((entry) => {
      const address = entryAddress(entry).trim().toLowerCase();
      if (!address.includes("@") || isOwn(address) || seen.has(address)) return false;
      seen.add(address);
      return true;
    });
  const toList = others(to);
  const ccList = others(cc);
  if (toList.length) return { to: toList.join(", "), cc: ccList.join(", ") };
  return { to: ccList.length ? ccList.join(", ") : to, cc: "" };
}

/** The files of a message being forwarded, inline pictures included (the forward's body is text).
 *  One that cannot be taken along is named in `left`; `unlisted` when the files cannot be listed. */
async function forwardedFiles(accountId: string, m: ThreadMessage) {
  const files: OutAttachment[] = [];
  const left: string[] = [];
  if (!m.has_attachments && !(m.is_html && m.body.includes("cid:"))) return { files, left, unlisted: false };
  const listed = await listAttachments(accountId, m.message_id).catch(() => null);
  let total = 0;
  for (const a of listed ?? []) {
    const file = total + a.size > ATTACHMENTS_MAX_MB * 1024 * 1024
      ? null
      : await previewAttachment(accountId, m.message_id, a.attachment_id, a.filename, a.mime_type).catch(() => null);
    if (!file) {
      left.push(a.filename);
      continue;
    }
    total += a.size;
    files.push({ filename: file.filename, mimeType: file.mime_type, dataB64: file.data_b64 });
  }
  return { files, left, unlisted: !listed };
}

// Two composers opened within one millisecond (queued mailto links) must not share a nonce: the
// second would replace the first without setting it aside.
let lastNonce = 0;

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
    nonce: (lastNonce = Math.max(Date.now(), lastNonce + 1)),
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
  const cached = state.aliasSigs[from] ?? state.accountSigs[accountId];
  if (cached !== undefined) return cached;
  if (accountId === state.activeAccount) return state.signature;
  return fetchSignature(accountId);
}

export function composeActions(get: StoreGet): ComposeActions {
  const signatureLoads = new Map<string, Promise<string>>();
  // Send-as identities by account: the last list that arrived, the load under way and the last
  // failure. The store's `aliases` can still hold another account's.
  const sendAs = new Map<string, SendAsInfo[]>();
  const sendAsLoads = new Map<string, Promise<SendAsInfo[]>>();
  const sendAsFailed = new Map<string, number>();
  // The account whose From addresses and contact groups the store holds.
  let listsOf: string | undefined;
  // A new message waiting for its account's send-as list: a second press does not open another.
  let openingNew = false;

  /** Ask for an account's send-as list. Never rejects: a failure answers with what is known. */
  const fetchSendAs = (accountId: string): Promise<SendAsInfo[]> => {
    const inFlight = sendAsLoads.get(accountId);
    if (inFlight) return inFlight;
    const known = () => sendAs.get(accountId) ?? [];
    if (Date.now() - (sendAsFailed.get(accountId) ?? -Infinity) < SEND_AS_RETRY_MS) {
      return Promise.resolve(known());
    }
    const load = listAliases(accountId)
      .then((list) => {
        sendAs.set(accountId, list);
        sendAsFailed.delete(accountId);
        return list;
      })
      .catch(() => {
        sendAsFailed.set(accountId, Date.now());
        return known();
      })
      .finally(() => sendAsLoads.delete(accountId));
    sendAsLoads.set(accountId, load);
    return load;
  };

  /** Whether `address` is the account or one of its send-as identities, as far as they are loaded:
   *  a reply never waits on the network. */
  const isOwn = (address: string, accountId: string): boolean => {
    const from = address.toLowerCase();
    if (from === accountId.toLowerCase()) return true;
    return (sendAs.get(accountId) ?? []).some((a) => a.email.toLowerCase() === from);
  };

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
      // Not kept: the next compose reads it again.
      .catch(() => "")
      .finally(() => signatureLoads.delete(accountId));

    signatureLoads.set(accountId, promise);
    return promise;
  };

  return {
    sigFor: (from, accountId) => {
      const s = get();
      const targetAccount = accountId || s.activeAccount || from;
      // Never `accountSigs[from]`: another account's address can be one this account sends as, and the
      // account of the message decides the signature.
      return (
        s.aliasSigs[from] ??
        s.accountSigs[targetAccount] ??
        (targetAccount === s.activeAccount ? s.signature : "")
      );
    },
    loadAliases: (accountId) => {
      const { activeAccount, setAliases, setComposeGroups } = get();
      const target = accountId || activeAccount;
      if (!target) return;
      // Another account's lists go at once, and a late reply for it does not bring them back.
      if (target !== listsOf) {
        listsOf = target;
        setAliases(sendAs.get(target) ?? []);
        setComposeGroups([]);
      }
      fetchSendAs(target).then((list) => { if (target === listsOf) setAliases(list); }).catch(() => {});
      warmPeopleCache(target).catch(() => {});
      listContactGroups(target)
        .catch(() => [])
        .then((groups) => { if (target === listsOf) setComposeGroups(groups); });
      loadAccountSignature(target).catch(() => {});
    },
    loadSendAs: (accountId) => {
      const known = sendAs.get(accountId);
      return known ? Promise.resolve(known) : fetchSendAs(accountId);
    },
    openDraft: (next) => {
      if (get().compose?.nonce !== next.nonce) stash(get);
      get().setCompose(next);
      get().loadAliases(next.accountId); // after the stash: a draft set aside is saved with its own names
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
      const { activeAccount: accountId, defaultAlias } = get();
      if (!accountId) return;
      const open = (from: string) => {
        const sig = get().sigFor(from, accountId);
        get().openDraft(baseCompose(accountId, { from, ...(sig ? seeded("\n\n", sig, "") : {}) }));
      };
      if (!defaultAlias || defaultAlias === accountId) return open(accountId);
      // The chosen default is one value for the app: it counts only where this account can send as it.
      const openAs = (list: SendAsInfo[]) =>
        open(list.some((a) => a.email === defaultAlias) ? defaultAlias : accountId);
      const known = sendAs.get(accountId);
      if (known) openAs(known);
      else if (!openingNew) {
        openingNew = true;
        void fetchSendAs(accountId).then((list) => {
          openingNew = false;
          openAs(list);
        });
      }
    },
    openComposeTo: (to, subject, body, bodyHtml) => {
      const s = get();
      const accountId = s.activeAccount;
      if (!accountId) return;
      // A mailto: link is untrusted: no line break or other control character reaches a header.
      const oneLine = (v: string) => v.replace(/\p{Cc}+/gu, " ").trim();
      const text = bodyHtml === undefined ? body : htmlToText(bodyHtml);
      const open = (sigv: string) => {
        const content: Partial<ComposeState> = sigv ? seeded(text ? `${text}\n\n` : "\n\n", sigv, "") : { body: text };
        if (bodyHtml !== undefined) {
          content.bodyHtml = `${bodyHtml}${sigv ? `-- <br>${signatureHtml(sigv)}` : ""}`;
        }
        get().openDraft(baseCompose(accountId, { to: oneLine(to), subject: oneLine(subject), ...content }));
      };
      // At a cold start the store's `signature` is still empty, not known to be empty: wait for the
      // account's own, a local read.
      const cached = s.aliasSigs[accountId] ?? s.accountSigs[accountId];
      if (cached !== undefined) open(cached);
      else void loadAccountSignature(accountId).then(open);
    },
    openReply: async (message, all) => {
      const s = get();
      if (!s.openThread) return;
      const thread = s.openThread;
      const accountId = thread.account_id;
      // An unsent draft is never what is answered: the latest message that is not one is.
      const m = message.draft ? [...s.threadMsgs].reverse().find((x) => !x.draft) : message;
      if (!m) return;
      const subj = /^re:/i.test(thread.subject)
        ? thread.subject
        : mailLabels().replySubject(thread.subject);
      // An answer to the account's own message goes to the people it was sent to (To, else Cc), not
      // back to the account. With neither, the recipient is left for the user.
      const own = isOwn(m.from_addr, accountId);
      const toBlank = !m.to_addrs.trim();
      const direct = own ? (toBlank ? m.cc_addrs : m.to_addrs) : (m.reply_to && m.reply_to.trim()) || m.from_addr;
      const others = own ? [toBlank ? "" : m.cc_addrs] : [m.to_addrs, m.cc_addrs];
      const { to, cc } = all
        ? replyAllRecipients(direct, others.filter((x) => x && x.trim()).join(", "), (a) => isOwn(a, accountId))
        : { to: direct, cc: "" };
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
      const subj = /^fwd:/i.test(thread.subject)
        ? thread.subject
        : mailLabels().forwardSubject(thread.subject);
      const text = (m.is_html ? htmlToText(m.body) : m.body).trim();
      const date = new Date(m.internal_date).toLocaleString();
      const hdr =
        `${mailLabels().forwardMarker}\n` +
        `${mailLabels().forwardFields(m.from_name, m.from_addr, date, thread.subject, m.to_addrs)}\n\n`;
      const forwarded = await forwardedFiles(accountId, m);
      const sigv = await resolveComposeSignature(get(), accountId, accountId, loadAccountSignature);
      const currentThread = get().openThread;
      if (!currentThread || currentThread.thread_id !== thread.thread_id || currentThread.account_id !== accountId) {
        return;
      }
      get().openDraft(baseCompose(accountId, {
        subject: subj,
        ...seeded("\n\n", sigv, `${sigv ? "\n\n" : ""}${hdr}${text}`),
        attachments: forwarded.files,
      }));
      // A forward without one of its files looks complete: say so.
      if (forwarded.unlisted || forwarded.left.length) {
        get().setErr(mailLabels().composeForwardFilesLeft(forwarded.unlisted ? null : forwarded.left.join(", ")));
      }
    },
  };
}

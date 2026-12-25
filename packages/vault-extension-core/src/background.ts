// The background controller: the only part of an extension that talks to the native host. It reads the browser through
// the ports passed in, calls the host, and delivers a plan's steps to the page. The decisions are the other modules'.
//
// Rules:
// - Origin, tab, frame and document come from the browser (webNavigation, sender), never from a page or a message body.
// - Fill starts only from the extension's own popup (a user gesture), never by a page or on load.
// - Every fill, reveal, list, capture and save first asks the engine, through the host, whether an agent session is active
//   (the lockdown). An agent session, or no confirmation, refuses the operation. Nothing is cached across operations.
// - Navigation, frame, focus and lockdown are re-verified after the host answers and before anything is delivered.
// - Secrets live only in local variables of one call, plus one pending captured login in memory (PendingStore).
// - Nothing is written to storage. A stopped worker starts again as "unconfirmed" with nothing held, so every listener is
//   added synchronously by the one call below.

import type { AddressLabels } from "./address.js";
import type { CardLabels } from "./card.js";
import { type FillPorts, requireOpen as requireOpenFor } from "./fill.js";
import {
  type FillTarget,
  type FrameSnapshot,
  checkFillFrame,
  proposeOrigin,
  proposeUpdate,
  tabAgreesWithTop,
  validCaptureFields,
} from "./frames.js";
import { POPUP_MESSAGES } from "./popup.js";
import { type HostPort, HostClient } from "./host.js";
import { type LockEvent, type LockState, type Operation, INITIAL, banner, guard, mustPurge, next } from "./lockdown.js";
import { type PageReport, parsePageReport } from "./login.js";
import { PAGE_MESSAGES } from "./page.js";
import { PendingStore } from "./pending.js";
import { Refusal } from "./refusal.js";
import {
  type FillWire,
  captureParams,
  capturedUsername,
  fillAddress,
  fillCard,
  fillLogin,
  pageParams,
  profileChoicesOf,
  summariesOf,
} from "./wire.js";

export interface BrowserTab {
  id?: number;
  url?: string;
  status?: string;
}

export interface BrowserSender {
  id?: string;
  tab?: BrowserTab;
  frameId?: number;
  url?: string;
}

export interface BrowserFrame {
  errorOccurred?: boolean;
  url: string;
  parentFrameId: number;
  documentId?: string;
  documentLifecycle?: string;
}

// The part of the WebExtension API (promise based) the controller uses.
export interface BackgroundBrowser {
  runtime: {
    id: string;
    getURL(path: string): string;
    connectNative(name: string): HostPort;
    onMessage: {
      addListener(
        listener: (message: unknown, sender: BrowserSender, respond: (reply: unknown) => void) => boolean | undefined,
      ): void;
    };
  };
  tabs: {
    get(tabId: number): Promise<BrowserTab>;
    query(query: { active?: boolean; lastFocusedWindow?: boolean }): Promise<BrowserTab[]>;
    sendMessage(tabId: number, message: unknown, options?: { frameId?: number; documentId?: string }): Promise<unknown>;
    onRemoved: { addListener(listener: (tabId: number) => void): void };
  };
  webNavigation: {
    getFrame(details: { tabId: number; frameId: number }): Promise<BrowserFrame | null | undefined>;
    onCommitted: { addListener(listener: (details: { tabId: number; frameId: number; url: string }) => void): void };
  };
  action: {
    setBadgeText(details: { tabId?: number; text: string }): Promise<void>;
  };
  scripting?: {
    executeScript(request: {
      target: { tabId: number; documentIds: [string] };
      files: [string];
    }): Promise<Array<{ frameId: number; documentId?: string }>>;
  };
  alarms: {
    create(name: string, info: { periodInMinutes: number }): void | Promise<void>;
    onAlarm: { addListener(listener: (alarm: { name: string }) => void): void };
  };
}

interface CommonBackgroundOptions {
  // The native messaging host's name.
  hostName: string;
  // The extension page whose messages count as the person's own gesture.
  popupPage: string;
  // The limits below default to BACKGROUND_DEFAULTS.
  requestTimeoutMs?: number;
  pollMinutes?: number;
  maxMatches?: number;
  maxChoices?: number;
  maxItemIdChars?: number;
  cardLabels: CardLabels;
  addressLabels: AddressLabels;
}

export type BackgroundOptions = CommonBackgroundOptions & (
  // The packaged isolated script is loaded on a selected fill, never on page load. Status is popup-only.
  { gesturePageScript: string; pollAlarm?: never; badge?: never }
  // Legacy static clients retain their poll, toolbar status and pending capture.
  | { gesturePageScript?: never; pollAlarm: string; badge: { locked: string; unconfirmed: string; pending: string } }
);

export const BACKGROUND_DEFAULTS = {
  requestTimeoutMs: 15000,
  pollMinutes: 0.5,
  maxMatches: 50,
  maxChoices: 50,
  maxItemIdChars: 128,
} as const;

// The wire version rightkit-vault-native-host answers.
const HOST_PROTOCOL = 1;

export function startBackground(api: BackgroundBrowser, given: BackgroundOptions): void {
  const options = {
    ...given,
    requestTimeoutMs: given.requestTimeoutMs ?? BACKGROUND_DEFAULTS.requestTimeoutMs,
    pollMinutes: given.pollMinutes ?? BACKGROUND_DEFAULTS.pollMinutes,
    maxMatches: given.maxMatches ?? BACKGROUND_DEFAULTS.maxMatches,
    maxChoices: given.maxChoices ?? BACKGROUND_DEFAULTS.maxChoices,
    maxItemIdChars: given.maxItemIdChars ?? BACKGROUND_DEFAULTS.maxItemIdChars,
  };
  // A monotonic clock for the freshness rules. It restarts with the worker, as does every state that uses it.
  const now = (): number => performance.now();

  // ---- native host ----------------------------------------------------------------------------------------------

  const pending = new PendingStore();
  let lockState: LockState = INITIAL;
  // The state this worker has put on the toolbar and the pages. Null until it has announced one: they may still show what
  // an earlier worker left, so the first answer is announced even when it equals INITIAL.
  let announced: LockState["kind"] | null = null;

  // One request, one reply, a timeout, a protocol check. A closed port is a lost host: every waiting request is refused,
  // and nothing can be confirmed and no secret outlives it.
  const host = new HostClient({
    connect: () => api.runtime.connectNative(options.hostName),
    protocol: HOST_PROTOCOL,
    timeoutMs: options.requestTimeoutMs,
    onLost: () => {
      applyLock({ type: "host_lost" });
    },
  });

  function hostCall(method: string, params: Record<string, unknown>): Promise<Record<string, unknown>> {
    return host.call(method, params);
  }

  function clearBadge(tabId: number): void {
    api.action.setBadgeText({ tabId, text: "" }).catch(() => {});
  }

  function dropAllPending(): void {
    for (const tabId of pending.clear()) clearBadge(tabId);
  }

  // ---- lockdown -------------------------------------------------------------------------------------------------

  function applyLock(event: LockEvent): LockState {
    lockState = next(lockState, event);
    if (options.gesturePageScript === undefined) {
      if (mustPurge(lockState)) dropAllPending();
      if (lockState.kind !== announced) {
        announced = lockState.kind;
        const text = lockState.kind === "open" ? "" : options.badge[lockState.kind];
        api.action.setBadgeText({ text }).catch(() => {});
        void broadcastLock(lockState.kind);
      }
    }
    return lockState;
  }

  async function broadcastLock(state: LockState["kind"]): Promise<void> {
    let tabs: BrowserTab[];
    try {
      tabs = await api.tabs.query({});
    } catch {
      return;
    }
    for (const tab of tabs) {
      if (tab.id !== undefined) api.tabs.sendMessage(tab.id, { type: PAGE_MESSAGES.lock, state }, { frameId: 0 }).catch(() => {});
    }
  }

  // Ask the engine now. The request's own send time stamps the answer. Any failure, in any form, is "unconfirmed".
  async function confirm(): Promise<LockState> {
    const sentAt = now();
    try {
      const raw = await hostCall("lockdown", {});
      return applyLock({ type: "reply", raw, at: sentAt });
    } catch (error) {
      return applyLock({ type: "failure", code: error instanceof Refusal ? error.code : "failed" });
    }
  }

  // A fresh confirmation, and the verdict on it. Throws Refusal("locked") or Refusal("unconfirmed").
  function requireOpen(operation: Operation): Promise<LockState> {
    return requireOpenFor(ports, operation);
  }

  // ---- what the browser says about the page ---------------------------------------------------------------------

  async function snapshot(tabId: number, frameId: number): Promise<FrameSnapshot> {
    const frame = await api.webNavigation.getFrame({ tabId, frameId });
    if (!frame) throw new Refusal("no_frame");
    return {
      tabId,
      frameId,
      parentFrameId: frame.parentFrameId,
      documentId: frame.documentId ?? null,
      documentLifecycle: frame.documentLifecycle ?? null,
      url: frame.url,
      errorOccurred: frame.errorOccurred === true,
    };
  }

  // The place a fill would go, as the browser reports it now: the top frame of the tab, active, https, with a document id,
  // agreeing with the tab. Only the top frame (frame 0) is offered to the host.
  async function fillTarget(tabId: number): Promise<FillTarget> {
    if (!Number.isInteger(tabId)) throw new Refusal("bad_tab");
    const top = await snapshot(tabId, 0);
    const verdict = checkFillFrame(top, top, []);
    if (!verdict.ok) throw new Refusal(verdict.reason);
    const tab = await api.tabs.get(tabId);
    if (!tabAgreesWithTop(tab, top)) {
      throw new Refusal(tab.status !== undefined && tab.status !== "complete" ? "page_loading" : "navigated");
    }
    return verdict.target;
  }

  async function requireActiveTab(tabId: number): Promise<void> {
    const [active] = await api.tabs.query({ active: true, lastFocusedWindow: true });
    if (!active || active.id !== tabId) throw new Refusal("focus_changed");
  }

  // The reply is data: the core checks every field by type and size (parsePageReport) before any rule sees it.
  async function describePage(tabId: number, documentId: string): Promise<PageReport> {
    const reply = (await api.tabs.sendMessage(tabId, { type: PAGE_MESSAGES.describe }, { documentId })) as
      | { ok?: unknown; result?: unknown }
      | undefined;
    const report = reply && reply.ok === true ? parsePageReport(reply.result) : null;
    if (report === null) throw new Refusal("describe_failed");
    return report;
  }

  // What the fill transaction reads the browser, the host and the page through. Each port is one browser or host call.
  const ports: FillPorts = {
    now,
    confirm,
    activeTab: requireActiveTab,
    target: fillTarget,
    describePage,
  };

  async function prepareGesturePage(tabId: number, documentId: string): Promise<void> {
    const script = options.gesturePageScript;
    if (script === undefined) return;
    if (!api.scripting) throw new Refusal("describe_failed");
    const results = await api.scripting.executeScript({
      target: { tabId, documentIds: [documentId] },
      files: [script],
    }).catch(() => { throw new Refusal("describe_failed"); });
    if (results.length !== 1 || results[0]?.frameId !== 0 || results[0]?.documentId !== documentId) {
      throw new Refusal("navigated");
    }
  }

  const wire: FillWire = {
    ports,
    call: hostCall,
    // The message names the document and never a frame id beside it (Chromium refuses both).
    send: (tabId, documentId, message) => api.tabs.sendMessage(tabId, message, { documentId }),
    maxItemIdChars: options.maxItemIdChars,
    cardLabels: options.cardLabels,
    addressLabels: options.addressLabels,
  };

  // ---- operations -----------------------------------------------------------------------------------------------

  function wireForGesture(documentId: unknown): FillWire {
    if (options.gesturePageScript === undefined) return wire;
    if (typeof documentId !== "string" || documentId.length === 0) throw new Refusal("navigated");
    return {
      ...wire,
      ports: {
        ...ports,
        preparePage: async (target) => {
          if (target.documentId !== documentId) throw new Refusal("navigated");
          await prepareGesturePage(target.tabId, target.documentId);
        },
      },
    };
  }

  async function choicesOf(target: FillTarget, kind: "card" | "identity") {
    const found = await hostCall("profiles", { ...pageParams(target), kind });
    return profileChoicesOf(found, options.maxChoices);
  }

  async function popupState(tabId: number): Promise<Record<string, unknown>> {
    const lock = await confirm();
    const verdict = guard(lock, "list", now());
    const out: Record<string, unknown> = {
      lock: verdict.allow ? "open" : banner(lock),
      exists: false,
      unlocked: false,
      origin: null,
      matches: [],
      cards: [],
      addresses: [],
      pending: null,
    };
    if (!verdict.allow) return out;
    const status = await hostCall("status", {});
    out.exists = status.exists === true;
    out.unlocked = status.unlocked === true;
    if (!out.unlocked) return out;
    if (options.gesturePageScript !== undefined) await requireActiveTab(tabId);
    const target = await fillTarget(tabId);
    out.origin = target.origin;
    if (options.gesturePageScript !== undefined) out.documentId = target.documentId;
    const items = summariesOf(await hostCall("matches", pageParams(target)), options.maxMatches);
    out.matches = items;
    out.cards = await choicesOf(target, "card");
    out.addresses = await choicesOf(target, "identity");
    if (options.gesturePageScript === undefined) {
      const captured = pending.get(tabId, now(), target.origin);
      if (captured) {
        const update = proposeUpdate(captured.username, items);
        out.pending = { username: captured.username, updateId: update ? update.id : null, updateTitle: update ? update.title : null };
      } else {
        clearBadge(tabId);
      }
    }
    return out;
  }

  async function saveCaptured(tabId: number, updateId: unknown): Promise<void> {
    try {
      await requireOpen("save");
      await requireActiveTab(tabId);
      const target = await fillTarget(tabId);
      const captured = pending.get(tabId, now(), target.origin);
      if (!captured) throw new Refusal("nothing_to_save"); // saved under the origin it was typed on, or not at all
      await hostCall("capture", captureParams(target, captured, updateId));
    } finally {
      if (pending.drop(tabId)) clearBadge(tabId);
    }
  }

  // ---- messages -------------------------------------------------------------------------------------------------

  function fromPopup(sender: BrowserSender): boolean {
    return (
      sender.id === api.runtime.id &&
      !sender.tab &&
      typeof sender.url === "string" &&
      sender.url === api.runtime.getURL(options.popupPage)
    );
  }

  function fromTopFrameContent(sender: BrowserSender): sender is BrowserSender & { tab: BrowserTab & { id: number } } {
    return (
      sender.id === api.runtime.id &&
      sender.tab !== undefined &&
      typeof sender.tab.id === "number" &&
      sender.frameId === 0 &&
      typeof sender.url === "string"
    );
  }

  async function onMessage(raw: unknown, sender: BrowserSender): Promise<unknown> {
    if (typeof raw !== "object" || raw === null) throw new Refusal("bad_message");
    const message = raw as Record<string, unknown>;
    if (typeof message.type !== "string") throw new Refusal("bad_message");
    switch (message.type) {
      case POPUP_MESSAGES.state:
        if (!fromPopup(sender)) throw new Refusal("bad_sender");
        return popupState(message.tabId as number);
      case POPUP_MESSAGES.fill:
        if (!fromPopup(sender)) throw new Refusal("bad_sender");
        await fillLogin(wireForGesture(message.documentId), message.tabId as number, message.itemId);
        return {};
      case POPUP_MESSAGES.card:
        if (!fromPopup(sender)) throw new Refusal("bad_sender");
        await fillCard(wireForGesture(message.documentId), message.tabId as number, message.itemId, message.withCode);
        return {};
      case POPUP_MESSAGES.address:
        if (!fromPopup(sender)) throw new Refusal("bad_sender");
        await fillAddress(wireForGesture(message.documentId), message.tabId as number, message.itemId, message.addressId);
        return {};
      case POPUP_MESSAGES.save:
        if (!fromPopup(sender)) throw new Refusal("bad_sender");
        if (options.gesturePageScript !== undefined) throw new Refusal("nothing_to_save");
        await saveCaptured(message.tabId as number, message.updateId);
        return {};
      case POPUP_MESSAGES.dismiss:
        if (!fromPopup(sender)) throw new Refusal("bad_sender");
        if (options.gesturePageScript === undefined && typeof message.tabId === "number" && pending.drop(message.tabId)) {
          clearBadge(message.tabId);
        }
        return {};
      case PAGE_MESSAGES.lockState: {
        if (options.gesturePageScript !== undefined) throw new Refusal("bad_message");
        // The static content script learns the state for its notice. A recent confirmation is reused for this; an operation never is.
        if (!fromTopFrameContent(sender)) throw new Refusal("bad_sender");
        const state = guard(lockState, "list", now()).allow ? lockState : await confirm();
        return { state: state.kind };
      }
      case PAGE_MESSAGES.captured: {
        if (options.gesturePageScript !== undefined) throw new Refusal("bad_message");
        // The origin is the browser's own report of the sender, not a field of the message.
        if (!fromTopFrameContent(sender)) throw new Refusal("bad_sender");
        const proposal = proposeOrigin(sender.url as string);
        if (!proposal.ok) throw new Refusal(proposal.reason);
        const { password } = message;
        const username = capturedUsername(message);
        if (!validCaptureFields(username, password)) throw new Refusal("bad_message");
        // Nothing is kept while an agent session is active or the engine cannot say there is none.
        await requireOpen("capture");
        pending.set(sender.tab.id, { origin: proposal.origin, username, password: password as string, at: now() });
        api.action.setBadgeText({ tabId: sender.tab.id, text: options.badge.pending }).catch(() => {});
        return {};
      }
      default:
        throw new Refusal("bad_message");
    }
  }

  api.runtime.onMessage.addListener((message, sender, sendResponse) => {
    onMessage(message, sender).then(
      (result) => sendResponse({ ok: true, result }),
      (error: unknown) => sendResponse({ ok: false, code: error instanceof Refusal ? error.code : "failed" }),
    );
    return true; // answer asynchronously
  });

  // Gesture-only consumers do not observe navigation or poll the native host as pages come and go.
  if (options.gesturePageScript !== undefined) return;

  // A captured password never follows the user to another origin, and never outlives its tab.
  api.webNavigation.onCommitted.addListener((details) => {
    if (details.frameId !== 0) return;
    const proposal = proposeOrigin(details.url);
    if (pending.navigated(details.tabId, proposal.ok ? proposal.origin : null)) clearBadge(details.tabId);
  });
  api.tabs.onRemoved.addListener((tabId) => {
    pending.drop(tabId);
  });

  // Keep the toolbar and the pages honest while nobody clicks: ask the engine on each alarm, and drop expired captures.
  // (An operation never relies on this: it asks for itself.)
  api.alarms.create(options.pollAlarm, { periodInMinutes: options.pollMinutes });
  api.alarms.onAlarm.addListener((alarm) => {
    if (alarm.name !== options.pollAlarm) return;
    for (const tabId of pending.expired(now())) {
      pending.drop(tabId);
      clearBadge(tabId);
    }
    void confirm();
  });
}

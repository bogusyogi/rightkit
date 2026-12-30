// The background controller: the only part of an extension that talks to the native host. Every rule is the core's: which
// sender may send what, what each message does, the lockdown, where a fill may go, what is held and for how long. This
// file registers the browser's listeners, hands each event to the core, and keeps the one call that injects a script.

import type { AddressLabels } from "./address.js";
import type { CardLabels } from "./card.js";
import type { HostPort } from "./host.js";
import { core, whenCore } from "./loader.js";
import { Refusal } from "./refusal.js";
import type { RequestSigner } from "./signer.js";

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
  // Keeps the session with the app while the browser runs. Without it the extension locks when its worker sleeps.
  storage?: {
    session?: {
      get(key: string): Promise<Record<string, unknown>>;
      set(items: Record<string, unknown>): Promise<void>;
      remove(key: string): Promise<void>;
    };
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
  // The pairing key (webCryptoSigner). With it every request is signed and a password fill spends a click token.
  signer?: RequestSigner;
  // Gesture mode only: offer to keep a login after a sign-in. The app's content script reports submitted forms, and the
  // app's engine decides what to offer. `badge` marks the tab.
  offers?: { badge: string };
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

export function startBackground(api: BackgroundBrowser, options: BackgroundOptions): void {
  // The one browser call the core does not make itself: the packaged page script, into exactly one document.
  function inject(tabId: number, documentId: string, script: string): Promise<unknown> {
    if (!api.scripting) throw new Refusal("describe_failed");
    return api.scripting.executeScript({
      target: { tabId, documentIds: [documentId] },
      files: [script],
    });
  }

  const background = whenCore(() => new core.Background(api, options, inject));

  // Every listener is added at once: a browser delivers the event that woke a worker only to those.
  api.runtime.onMessage.addListener((message, sender, sendResponse) => {
    const failed = () => sendResponse({ ok: false, code: "failed" });
    background((ready) => void ready.message(message, sender).then(sendResponse, failed), failed);
    return true; // answer asynchronously
  });
  api.webNavigation?.onCommitted?.addListener((details) => background((ready) => ready.committed(details)));
  api.tabs.onRemoved?.addListener((tabId) => background((ready) => ready.removed(tabId)));
  api.alarms?.onAlarm?.addListener((alarm) => background((ready) => ready.alarm(alarm.name)));
}

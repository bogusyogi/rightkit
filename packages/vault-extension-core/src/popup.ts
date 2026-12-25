// The popup's side of the background controller: it asks for the state of the active tab and carries the person's choice
// back. One click sends one request. Every view is data with its actions; the app draws it and words it. A password, a
// card number and a security code are never part of any of it.

// The messages between the popup and the background controller.
export const POPUP_MESSAGES = {
  state: "popup:state",
  fill: "popup:fill",
  card: "popup:card",
  address: "popup:address",
  save: "popup:save",
  dismiss: "popup:dismiss",
} as const;

// The background's answer to a popup message.
export interface PopupReply {
  ok?: unknown;
  code?: unknown;
  result?: unknown;
}

// The part of the extension API the popup uses.
export interface PopupBrowser {
  runtime: { sendMessage(message: unknown): Promise<unknown> };
  tabs: { query(query: { active: boolean; currentWindow: boolean }): Promise<{ id?: number }[]> };
}

export interface PopupLogin {
  id: string;
  title: string;
  username: string;
  fill(): void;
}

export interface PopupCard {
  id: string;
  title: string;
  label: string;
  // `withCode` also writes the security code, which the owner chooses each time.
  fill(withCode: boolean): void;
}

export interface PopupAddress {
  id: string;
  title: string;
  label: string;
  fill(): void;
}

export interface PopupPending {
  username: string;
  update: boolean;
  updateTitle: string;
  save(): void;
  dismiss(): void;
}

export type PopupView =
  // A lockdown is reported, or the background cannot confirm there is none: nothing is offered.
  | { kind: "locked" }
  | { kind: "unconfirmed" }
  | { kind: "noVault" }
  | { kind: "appLocked" }
  | { kind: "noPage" }
  | { kind: "waiting" }
  | { kind: "sent" }
  | { kind: "refused"; code: string; back(): void }
  | {
      kind: "ready";
      origin: string | null;
      pending: PopupPending | null;
      logins: PopupLogin[];
      cards: PopupCard[];
      addresses: PopupAddress[];
    };

export interface PopupOptions {
  onView(view: PopupView): void;
  // Closes the popup after a fill.
  close(): void;
}

interface Summary {
  id: string;
  title: string;
  username: string;
  label: string;
  address: string | null;
}

export async function startPopup(api: PopupBrowser, options: PopupOptions): Promise<void> {
  // One fill at a time and one answer to the capture at a time; a fill still goes out while a save waits for the app.
  const running = { fill: false, capture: false };

  async function send(message: Record<string, unknown>): Promise<Record<string, unknown>> {
    const reply = (await api.runtime.sendMessage(message)) as PopupReply | undefined;
    if (!reply || reply.ok !== true) throw new Error(typeof reply?.code === "string" ? reply.code : "failed");
    return (reply.result ?? {}) as Record<string, unknown>;
  }

  // A refusal is shown with a way back to the list.
  function refuse(error: unknown, tabId: number): void {
    const code = error instanceof Error ? error.message : "failed";
    options.onView({ kind: "refused", code, back: () => void render(tabId) });
  }

  async function once(action: keyof typeof running, tabId: number, work: () => Promise<void>): Promise<void> {
    if (running[action]) return;
    running[action] = true;
    try {
      await work();
    } catch (error) {
      refuse(error, tabId);
    } finally {
      running[action] = false;
    }
  }

  // While the background works (a card waits for the owner in the app) the page says so, and a success closes the popup.
  const fill = (tabId: number, message: Record<string, unknown>): void =>
    void once("fill", tabId, async () => {
      options.onView({ kind: "waiting" });
      await send(message);
      options.close();
    });

  async function render(tabId: number): Promise<void> {
    let state: Record<string, unknown>;
    try {
      state = await send({ type: POPUP_MESSAGES.state, tabId });
    } catch (error) {
      return refuse(error, tabId);
    }
    if (state.lock !== "open") return options.onView({ kind: state.lock === "locked" ? "locked" : "unconfirmed" });
    if (!state.exists) return options.onView({ kind: "noVault" });
    if (!state.unlocked) return options.onView({ kind: "appLocked" });

    const target = typeof state.documentId === "string" ? { documentId: state.documentId } : {};
    const list = (value: unknown): Summary[] => (Array.isArray(value) ? (value as Summary[]) : []);
    const waiting = state.pending as { username: string; updateId: string | null; updateTitle: string | null } | null;
    const pending: PopupPending | null = waiting
      ? {
          username: waiting.username,
          update: waiting.updateId !== null,
          updateTitle: waiting.updateTitle ?? "",
          save: () =>
            void once("capture", tabId, async () => {
              await send({ type: POPUP_MESSAGES.save, tabId, updateId: waiting.updateId });
              options.onView({ kind: "sent" });
            }),
          dismiss: () =>
            void once("capture", tabId, async () => {
              await send({ type: POPUP_MESSAGES.dismiss, tabId }).catch(() => {});
              await render(tabId);
            }),
        }
      : null;

    options.onView({
      kind: "ready",
      origin: typeof state.origin === "string" ? state.origin : null,
      pending,
      logins: list(state.matches).map((item) => ({
        id: item.id,
        title: item.title,
        username: item.username,
        fill: () => fill(tabId, { type: POPUP_MESSAGES.fill, tabId, itemId: item.id, ...target }),
      })),
      cards: list(state.cards).map((card) => ({
        id: card.id,
        title: card.title,
        label: card.label,
        fill: (withCode: boolean) => fill(tabId, { type: POPUP_MESSAGES.card, tabId, itemId: card.id, withCode, ...target }),
      })),
      addresses: list(state.addresses).map((address) => ({
        id: address.id,
        title: address.title,
        label: address.label,
        fill: () => fill(tabId, { type: POPUP_MESSAGES.address, tabId, itemId: address.id, addressId: address.address, ...target }),
      })),
    });
  }

  const [tab] = await api.tabs.query({ active: true, currentWindow: true });
  if (tab && typeof tab.id === "number") void render(tab.id);
  else options.onView({ kind: "noPage" });
}

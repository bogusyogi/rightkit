// The popup's side of the background controller: it asks for the state of the active tab and carries the person's choice
// back. The core decides what each state shows and what each choice sends; the app draws the view and words it. A
// password, a card number and a security code are never part of any of it.
import { core, loadCore } from "./loader.js";

// The messages between the popup and the background controller.
export const POPUP_MESSAGES = {
  state: "popup:state",
  fill: "popup:fill",
  card: "popup:card",
  address: "popup:address",
  save: "popup:save",
  dismiss: "popup:dismiss",
  never: "popup:never",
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
  // Never ask about this site again, where the app keeps that list.
  never?(): void;
  // Present where the app could not tell which login is meant: each `save` changes that one, and `save` above then saves
  // a new login.
  choices?: PopupChoice[];
}

export interface PopupChoice {
  id: string;
  title: string;
  username: string;
  save(): void;
}

export type PopupView =
  // A lockdown is reported, or the background cannot confirm there is none: nothing is offered.
  | { kind: "locked" }
  | { kind: "unconfirmed" }
  // This browser is not paired: the person approves it in the app, where the same six digits show.
  | { kind: "unpaired"; code: string; retry(): void }
  | { kind: "noVault" }
  // `deviceUnlock: false`: the app says Touch ID or Windows Hello is not set up or cannot be used, so it is not offered.
  | { kind: "appLocked"; deviceUnlock?: false }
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

export async function startPopup(api: PopupBrowser, options: PopupOptions): Promise<void> {
  await loadCore();
  await core.start_popup(api, options);
}

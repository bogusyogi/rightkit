// Work an older version of the app left in the send queue. The host holds it until the person decides.
import { invoke } from "./invoke.js";

export interface HeldMessage {
  id: string;
  account_id: string;
  to: string;
  subject: string;
  scheduled_ms: number | null;
  created_ms: number;
}

export interface HeldChange {
  id: string;
  account_id: string;
  thread_id: string;
  subject: string | null;
  op_class: string;
  add_labels: string[];
  rem_labels: string[];
  created_ms: number;
}

export interface HeldWork {
  messages: HeldMessage[];
  changes: HeldChange[];
}

export type HeldKind = "message" | "change";

export function heldWorkList(): Promise<HeldWork> {
  return invoke<HeldWork>("held_work_list");
}

export function heldWorkSendAgain(kind: HeldKind, id: string): Promise<void> {
  return invoke<void>("held_work_send_again", { kind, id });
}

export function heldWorkDiscard(kind: HeldKind, id: string): Promise<void> {
  return invoke<void>("held_work_discard", { kind, id });
}

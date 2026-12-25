// What the agent is waiting for: requests to answer, effect and permission approvals, mandates and the stopped state.
// The wire types, the answer rules and the state of each card and of the list. The host draws every card and owns every word.
import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { getPlatform, type Platform } from "@rightkit/platform-ui";
import { errText } from "@rightkit/settings-ui/core";
import { signOwnerChallenge, type OwnerSign } from "@rightkit/settings-ui/owner-pin-logic";
import { clearVisibleInterval, visibleInterval } from "./visible.js";
import { useVisiblePoll } from "./visiblePoll.js";

export type RequestKind =
  | "question"
  | "structured-input"
  | "artifact-input"
  | "private-input"
  | "credential-setup"
  | "connect-account"
  | "payment-method-setup"
  | "browser-takeover"
  | "permission-grant"
  | "effect-approval"
  | "manual-action";

export type FieldType = "text" | "number" | "boolean" | "date" | "date-time" | "choice" | "file";

export interface NeedsPending {
  request_id: string;
  revision: number;
  kind: RequestKind;
  purpose: string;
  sensitivity: "ordinary" | "sensitive" | "protected";
  state: string;
  task_id: string;
  agent_id: string;
  expires_at_ms: number;
}

export interface NeedsField {
  name: string;
  label: string;
  field_type: FieldType;
  required: boolean;
  choices?: string[];
}

export interface Mandate {
  words: string;
  action: string;
  target: string;
  limit: string;
  currency: string;
  span: string;
  expires_at_ms: number | null;
  spent: string;
  revision: number;
}

export interface NeedsView {
  request_id: string;
  revision: number;
  kind: RequestKind;
  purpose: string;
  sensitivity: "ordinary" | "sensitive" | "protected";
  state: string;
  expires_at_ms: number;
  fields: NeedsField[];
  answered: string[];
  needs_step_up: boolean;
  effect_class?: string;
  digest?: string;
  mandate?: Mandate;
}

export type ResponseValue =
  | { form: "inline"; value: unknown }
  | { form: "reference"; reference: string }
  | { form: "withheld" };

export interface ResponseField {
  name: string;
  value: ResponseValue;
}

export type Answer = "once" | "conversation" | "always" | "deny";

export interface NeedsOutcome {
  id: string;
  outcome: "partial" | "awaiting_verification" | "satisfied" | "duplicate";
  result: unknown;
}

export interface ApprovalItem {
  id: string;
  scope: string;
  class: string;
  origin: string;
  summary: string;
  created: number | string;
  digest: string;
  detail?: unknown;
  answers: Answer[];
}

/** An answered request that let its task go on. */
export interface NeedsWake {
  requestId: string;
  revision: number;
  taskId: string;
  stepId: string;
  wakesTask: boolean;
  result: unknown;
}

export interface NeedsClient {
  list(): Promise<{ requests: NeedsPending[] }>;
  get(requestId: string): Promise<NeedsView>;
  respond(requestId: string, revision: number, fields: ResponseField[], idempotencyKey: string): Promise<NeedsOutcome>;
  cancel(requestId: string): Promise<unknown>;
  agentState(): Promise<{ stopped: boolean }>;
  agentResume(): Promise<unknown>;
  approvals(): Promise<{ approvals: ApprovalItem[] }>;
  approve(id: string, digest: string, answer: Answer, pin: string): Promise<unknown>;
  approveOwner(id: string, digest: string, answer: Answer): Promise<unknown>;
}

export interface NeedsOwner {
  /** True when the platform's owner check is not offered, so only the PIN can approve. */
  pinOnly(): boolean;
  /** Whether the PIN field is offered at all. */
  pinOffered(): Promise<boolean>;
}

/** A failure to show: the host error's own text, or the host's word for the failure when that text is empty. */
export type NeedsFailure = { kind: "text"; text: string } | { kind: "key"; key: "cancelFailed" | "loadFailed" | "pinRequired" };

const REFRESH_MS = 5_000;
const COUNT_MS = 15_000;
const SCOPE_REFUSED_CLASSES = ["send", "publish", "delete"];

function failure(e: unknown, key?: "cancelFailed" | "loadFailed"): NeedsFailure {
  const text = errText(e);
  return text === "" && key !== undefined ? { kind: "key", key } : { kind: "text", text };
}

function newKey(): string {
  if (typeof crypto.randomUUID === "function") return crypto.randomUUID();
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** Whether a scope may be granted for the whole conversation or always: not for sending, publishing or deleting. */
export function scopeWideAllowed(effectClass: string | undefined): boolean {
  return effectClass !== undefined && !SCOPE_REFUSED_CLASSES.includes(effectClass.toLowerCase());
}

/** The answers offered: a scope wider than this once only where it is allowed. A denial is always offered. */
export const answerChoices = (wide: boolean): Answer[] => (wide ? ["once", "conversation", "always", "deny"] : ["once", "deny"]);

export type FieldControl =
  | { control: "checkbox" }
  | { control: "select" }
  | { control: "textarea" }
  | { control: "input"; type: "number" | "date" | "datetime-local" | "text"; file: boolean };

/** How a requested field is filled in. A file is typed as a reference, in a text box. */
export function fieldControl(type: FieldType): FieldControl {
  if (type === "boolean") return { control: "checkbox" };
  if (type === "choice") return { control: "select" };
  if (type === "text") return { control: "textarea" };
  return { control: "input", type: type === "number" || type === "date" ? type : type === "date-time" ? "datetime-local" : "text", file: type === "file" };
}

/** A checkbox field's value, as `toResponse` reads it. */
export const checkedValue = (checked: boolean): string => (checked ? "true" : "false");
export const isChecked = (value: string): boolean => value === checkedValue(true);

/** Requests answered with the four choices. */
export const isApprovalKind = (kind: RequestKind): boolean => kind === "effect-approval" || kind === "permission-grant";

/** Requests confirmed with one button and no fields. */
export const isStatusOnlyKind = (kind: RequestKind): boolean =>
  kind === "connect-account" ||
  kind === "manual-action" ||
  kind === "browser-takeover" ||
  kind === "payment-method-setup" ||
  kind === "credential-setup";

/** What an opened request shows: its mandate to confirm, the four answers, one "done" button, its fields, or nothing to do. */
export type NeedsShape = "mandate" | "answers" | "done" | "form" | "none";

export function needsShape(kind: RequestKind, view: Pick<NeedsView, "mandate" | "fields">): NeedsShape {
  if (view.mandate) return "mandate";
  if (isApprovalKind(kind)) return "answers";
  if (view.fields.length > 0) return "form";
  return isStatusOnlyKind(kind) ? "done" : "none";
}

/** The fields still to be filled; an answered one is not asked again. */
export const unansweredFields = (view: Pick<NeedsView, "fields" | "answered">): NeedsField[] => view.fields.filter((f) => !view.answered.includes(f.name));

export function toResponse(field: NeedsField, raw: string): ResponseField {
  if (field.field_type === "file") return { name: field.name, value: { form: "reference", reference: raw } };
  if (field.field_type === "number") return { name: field.name, value: { form: "inline", value: Number(raw) } };
  if (field.field_type === "boolean") return { name: field.name, value: { form: "inline", value: raw === "true" } };
  return { name: field.name, value: { form: "inline", value: raw } };
}

/** How the owner agreed to an approval; a denial needs no proof. */
export type ApprovalProof = { method: "pin"; pin?: string } | { method: "os" } | { method: "sig"; sig: unknown } | Record<string, never>;

export interface ApprovalAnswersHost<T> {
  answer(id: string, digest: string, answer: Answer, proof: ApprovalProof): Promise<T>;
  /** The companion's check that signs a challenge. Only macOS has it; elsewhere the host asks the owner itself. */
  sign: OwnerSign;
  /** The platform this runs on, when not the detected one. */
  platform?: Platform;
  /** The remote requests waiting, with the client each belongs to. */
  waiting(): Promise<{ items?: { id?: string; client?: string }[] }>;
}

/** `NeedsClient`'s two ways to answer an approval: with the PIN, or with the platform's owner check. */
export const approvalAnswers = <T>(host: ApprovalAnswersHost<T>, words: { gone: string; cancelled: string; failed: string }) => ({
  approve: (id: string, digest: string, answer: Answer, pin?: string): Promise<T> =>
    host.answer(id, digest, answer, answer === "deny" ? {} : { method: "pin", pin }),
  approveOwner: async (id: string, digest: string, answer: Answer): Promise<T> => {
    const sign = (host.platform ?? getPlatform()) === "macos" ? host.sign : null;
    if (!sign) return host.answer(id, digest, answer, { method: "os" });
    const client = (await host.waiting()).items?.find((row) => row.id === id)?.client;
    if (client === undefined) throw new Error(words.gone);
    const signed = await signOwnerChallenge(sign, { op: "approve", challenge: id, digest, client });
    if (!signed.proof) throw new Error(signed.answer.reason === "cancelled" ? words.cancelled : words.failed);
    return host.answer(id, digest, answer, { method: "sig", sig: signed.proof.sig });
  },
});

/** How many requests and approvals wait, for a badge. A list that cannot be read counts as empty. */
export function useNeedsCount(client: Pick<NeedsClient, "list" | "approvals">): number {
  const [count, setCount] = useState(0);
  const read = async () => {
    const [needs, asks] = await Promise.all([client.list().catch(() => ({ requests: [] })), client.approvals().catch(() => ({ approvals: [] }))]);
    return needs.requests.length + asks.approvals.length;
  };
  useVisiblePoll(read, COUNT_MS, (outcome) => { if (outcome.ok) setCount(outcome.value); });
  return count;
}

/** The list: requests, approvals and the stopped state, read every few seconds. `finished` runs after a card answers. */
export function useNeedsYou(client: NeedsClient) {
  const [requests, setRequests] = useState<NeedsPending[]>([]);
  const [approvals, setApprovals] = useState<ApprovalItem[]>([]);
  const [stopped, setStopped] = useState<boolean | null>(false);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<NeedsFailure | null>(null);
  const [notice, setNotice] = useState<NeedsOutcome["outcome"] | null>(null);
  // Kept apart from `error`: the timed read must not erase why a resume failed.
  const [resumeError, setResumeError] = useState<NeedsFailure | null>(null);
  const latest = useRef(0);

  const load = useCallback(() => {
    const ticket = ++latest.current;
    client
      .agentState()
      .then((answer) => {
        if (ticket !== latest.current) return;
        setStopped(answer.stopped === true);
        if (answer.stopped !== true) setResumeError(null);
      })
      .catch(() => {
        if (ticket === latest.current) setStopped(null);
      });
    client
      .approvals()
      .then((answer) => {
        if (ticket === latest.current) setApprovals(Array.isArray(answer.approvals) ? answer.approvals : []);
      })
      .catch(() => {
        if (ticket === latest.current) setApprovals([]);
      });
    client
      .list()
      .then((answer) => {
        if (ticket !== latest.current) return;
        setRequests(Array.isArray(answer.requests) ? answer.requests : []);
        setError(null);
        setLoaded(true);
      })
      .catch((e: unknown) => {
        if (ticket !== latest.current) return;
        setRequests([]);
        setError(failure(e, "loadFailed"));
        setLoaded(true);
      });
  }, [client]);

  useEffect(() => {
    load();
    const timer = visibleInterval(load, REFRESH_MS);
    return () => clearVisibleInterval(timer);
  }, [load]);

  const resume = () => {
    setResumeError(null);
    client
      .agentResume()
      .then(load)
      .catch((e: unknown) => setResumeError(failure(e)));
  };

  /** A card answered: show its outcome, if any, and read the list again. */
  const finished = (outcome?: NeedsOutcome["outcome"]) => {
    setNotice(outcome ?? null);
    load();
  };

  return { requests, approvals, stopped, loaded, error: resumeError ?? error, notice, resume, finished };
}

/** One request card: its view once opened, the answer it sends, and the withdraw. */
export function useNeedsCard(pending: NeedsPending, client: NeedsClient, onDone: (outcome?: NeedsOutcome["outcome"]) => void) {
  const [view, setView] = useState<NeedsView | null>(null);
  const [open, setOpen] = useState(false);
  const [values, setValues] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<NeedsFailure | null>(null);
  const key = useRef(newKey());

  const expand = () => {
    setOpen(true);
    setError(null);
    client
      .get(pending.request_id)
      .then(setView)
      .catch((e: unknown) => setError(failure(e)));
  };

  const send = (fields: ResponseField[]) => {
    if (!view) return;
    setBusy(true);
    setError(null);
    client
      .respond(view.request_id, view.revision, fields, key.current)
      .then((outcome) => {
        key.current = newKey();
        onDone(outcome.outcome);
      })
      .catch((e: unknown) => setError(failure(e)))
      .finally(() => setBusy(false));
  };

  const withdraw = () => {
    setBusy(true);
    client
      .cancel(pending.request_id)
      .then(() => onDone())
      .catch((e: unknown) => setError(failure(e, "cancelFailed")))
      .finally(() => setBusy(false));
  };

  const submitForm = (event: FormEvent) => {
    event.preventDefault();
    if (!view) return;
    send(view.fields.filter((f) => values[f.name] !== undefined && values[f.name] !== "").map((f) => toResponse(f, values[f.name])));
  };

  const answerWith = (answer: Answer) => send([{ name: "answer", value: { form: "inline", value: answer } }]);

  return {
    view,
    open,
    busy,
    error,
    approvalLike: isApprovalKind(pending.kind),
    statusOnly: isStatusOnlyKind(pending.kind),
    shape: view ? needsShape(pending.kind, view) : "none",
    fields: view ? unansweredFields(view) : [],
    valueOf: (name: string): string => values[name] ?? "",
    setValue: (name: string, value: string) => setValues((prev) => ({ ...prev, [name]: value })),
    expand,
    close: () => setOpen(false),
    withdraw,
    submitForm,
    answerWith,
  };
}

/** One approval card: the PIN, or the owner check when no PIN is typed, and the four answers. */
export function useApprovalCard(item: ApprovalItem, client: NeedsClient, owner: NeedsOwner, onDone: () => void) {
  const [pin, setPin] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<NeedsFailure | null>(null);
  const [pinShown, setPinShown] = useState(true);
  const osAllowed = !owner.pinOnly();

  useEffect(() => {
    let live = true;
    owner.pinOffered().then((offered) => {
      if (live) setPinShown(offered);
    });
    return () => {
      live = false;
    };
  }, [owner]);

  const answer = (choice: Answer) => {
    const viaOs = choice !== "deny" && pin === "" && osAllowed;
    if (choice !== "deny" && pin === "" && !viaOs) {
      setError({ kind: "key", key: "pinRequired" });
      return;
    }
    setBusy(true);
    setError(null);
    (viaOs ? client.approveOwner(item.id, item.digest, choice) : client.approve(item.id, item.digest, choice, pin))
      .then(() => {
        setPin("");
        onDone();
      })
      .catch((e: unknown) => setError(failure(e)))
      .finally(() => setBusy(false));
  };

  /** A scope wider than this once is offered only when the request allows one for the conversation. */
  const wide = item.answers.includes("conversation");

  return { pin, setPin, busy, error, pinShown, osAllowed, wide, answer };
}

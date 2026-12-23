// What the agent is waiting for: requests to answer, effect and permission approvals, mandates and the stopped state.
// The host owns the commands, the owner check, the words and the stylesheet for the `needs-*` classes.
import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { Badge, Button } from "@rightkit/react-shell/react";
import { errText } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "../visible.js";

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
  /** The name of this platform's owner check. */
  way: string;
  pinOnly(): boolean;
  pinOffered(): Promise<boolean>;
}

export interface NeedsLabels {
  answerAlways: string;
  answerAlwaysHint: string;
  answerConversation: string;
  answerConversationHint: string;
  answerDeny: string;
  answerDenyHint: string;
  answerOnce: string;
  answerOnceHint: string;
  approvalsTitle: string;
  awaitingVerification: string;
  cancelFailed: string;
  cancelRequest: string;
  chooseFile: string;
  chooseOne: string;
  close: string;
  connectDone: string;
  digestLabel: string;
  duplicate: string;
  empty: string;
  expires: (at: string) => string;
  fourAnswerTitle: string;
  intro: string;
  kindArtifactInput: string;
  kindBrowserTakeover: string;
  kindConnectAccount: string;
  kindCredentialSetup: string;
  kindEffectApproval: string;
  kindManualAction: string;
  kindPaymentMethodSetup: string;
  kindPermissionGrant: string;
  kindPrivateInput: string;
  kindQuestion: string;
  kindStructuredInput: string;
  loadFailed: string;
  mandateAction: string;
  mandateConfirm: string;
  mandateExpires: string;
  mandateLimit: string;
  mandateNote: string;
  mandateRevision: (n: number) => string;
  mandateSpan: string;
  mandateSpent: string;
  mandateTarget: string;
  mandateTitle: string;
  mandateWords: string;
  manualDone: string;
  open: string;
  osHint: (way: string) => string;
  osOnly: (way: string) => string;
  partial: string;
  pinLabel: string;
  pinRequired: string;
  privateHandoff: string;
  protectedLabel: string;
  reading: string;
  resume: string;
  scopeRefused: string;
  sending: string;
  sensitive: string;
  sent: string;
  stepUp: string;
  stopUnknown: string;
  stopped: string;
  submit: string;
}

const REFRESH_MS = 5_000;
const SCOPE_REFUSED_CLASSES = ["send", "publish", "delete"];

function newKey(): string {
  if (typeof crypto.randomUUID === "function") return crypto.randomUUID();
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

export function kindLabel(kind: RequestKind, t: NeedsLabels): string {
  switch (kind) {
    case "question":
      return t.kindQuestion;
    case "structured-input":
      return t.kindStructuredInput;
    case "artifact-input":
      return t.kindArtifactInput;
    case "private-input":
      return t.kindPrivateInput;
    case "credential-setup":
      return t.kindCredentialSetup;
    case "connect-account":
      return t.kindConnectAccount;
    case "payment-method-setup":
      return t.kindPaymentMethodSetup;
    case "browser-takeover":
      return t.kindBrowserTakeover;
    case "permission-grant":
      return t.kindPermissionGrant;
    case "effect-approval":
      return t.kindEffectApproval;
    case "manual-action":
      return t.kindManualAction;
  }
}

function outcomeText(outcome: NeedsOutcome, t: NeedsLabels): string {
  switch (outcome.outcome) {
    case "satisfied":
      return t.sent;
    case "awaiting_verification":
      return t.awaitingVerification;
    case "partial":
      return t.partial;
    default:
      return t.duplicate;
  }
}

export function scopeWideAllowed(effectClass: string | undefined): boolean {
  return effectClass !== undefined && !SCOPE_REFUSED_CLASSES.includes(effectClass.toLowerCase());
}

function MandateCard({ mandate, busy, onConfirm, labels: t, locale }: { mandate: Mandate; busy: boolean; onConfirm: () => void; labels: NeedsLabels; locale: () => string | undefined }) {
  return (
    <section className="needs-card" aria-label={t.mandateTitle}>
      <div className="needs-card__head">
        <h2>{t.mandateTitle}</h2>
        <span className="needs-card__badges"><Badge>{t.mandateRevision(mandate.revision)}</Badge></span>
      </div>
      <dl className="needs-mandate">
        <dt>{t.mandateWords}</dt>
        <dd>{mandate.words}</dd>
        <dt>{t.mandateAction}</dt>
        <dd>{mandate.action}</dd>
        <dt>{t.mandateTarget}</dt>
        <dd>{mandate.target}</dd>
        <dt>{t.mandateLimit}</dt>
        <dd>{mandate.limit} {mandate.currency}</dd>
        <dt>{t.mandateSpan}</dt>
        <dd>{mandate.span}</dd>
        {mandate.expires_at_ms !== null && (
          <>
            <dt>{t.mandateExpires}</dt>
            <dd>{new Date(mandate.expires_at_ms).toLocaleString(locale())}</dd>
          </>
        )}
        <dt>{t.mandateSpent}</dt>
        <dd>{mandate.spent} {mandate.currency}</dd>
      </dl>
      <p className="needs-muted">{t.mandateNote}</p>
      <div className="needs-card__actions">
        <Button variant="primary" disabled={busy} onClick={onConfirm}>{t.mandateConfirm}</Button>
      </div>
    </section>
  );
}

function FourAnswerCard({
  labels: t,
  wide,
  digest,
  busy,
  onAnswer,
}: {
  labels: NeedsLabels;
  wide: boolean;
  digest: string | undefined;
  busy: boolean;
  onAnswer: (answer: Answer) => void;
}) {
  const options: { answer: Answer; label: string; hint: string; show: boolean }[] = [
    { answer: "once", label: t.answerOnce, hint: t.answerOnceHint, show: true },
    { answer: "conversation", label: t.answerConversation, hint: t.answerConversationHint, show: wide },
    { answer: "always", label: t.answerAlways, hint: t.answerAlwaysHint, show: wide },
    { answer: "deny", label: t.answerDeny, hint: t.answerDenyHint, show: true },
  ];
  return (
    <div className="needs-form" role="group" aria-label={t.fourAnswerTitle}>
      {digest && <p className="needs-digest">{t.digestLabel}: {digest}</p>}
      <div className="needs-four">
        {options.filter((o) => o.show).map((o) => (
          <button key={o.answer} type="button" disabled={busy} className={o.answer === "deny" ? "needs-four--deny" : undefined} onClick={() => onAnswer(o.answer)}>
            <strong>{o.label}</strong>
            <span>{o.hint}</span>
          </button>
        ))}
      </div>
      {!wide && <p className="needs-muted">{t.scopeRefused}</p>}
    </div>
  );
}

function FieldInput({ field, value, onChange, labels: t }: { field: NeedsField; value: string; onChange: (value: string) => void; labels: NeedsLabels }) {
  const id = `needs-field-${field.name}`;
  if (field.field_type === "boolean") {
    return (
      <label className="needs-field needs-field--check" htmlFor={id}>
        <input id={id} type="checkbox" checked={value === "true"} onChange={(e) => onChange(e.target.checked ? "true" : "false")} />
        <span>{field.label}</span>
      </label>
    );
  }
  let control;
  if (field.field_type === "choice") {
    control = (
      <select id={id} value={value} required={field.required} onChange={(e) => onChange(e.target.value)}>
        <option value="">{t.chooseOne}</option>
        {(field.choices ?? []).map((choice) => <option key={choice} value={choice}>{choice}</option>)}
      </select>
    );
  } else if (field.field_type === "text") {
    control = <textarea id={id} value={value} required={field.required} onChange={(e) => onChange(e.target.value)} />;
  } else {
    const type = field.field_type === "number" ? "number" : field.field_type === "date" ? "date" : field.field_type === "date-time" ? "datetime-local" : "text";
    control = <input id={id} type={type} value={value} required={field.required} placeholder={field.field_type === "file" ? t.chooseFile : undefined} onChange={(e) => onChange(e.target.value)} />;
  }
  return (
    <label className="needs-field" htmlFor={id}>
      <span>{field.label}</span>
      {control}
    </label>
  );
}

function toResponse(field: NeedsField, raw: string): ResponseField {
  if (field.field_type === "file") return { name: field.name, value: { form: "reference", reference: raw } };
  if (field.field_type === "number") return { name: field.name, value: { form: "inline", value: Number(raw) } };
  if (field.field_type === "boolean") return { name: field.name, value: { form: "inline", value: raw === "true" } };
  return { name: field.name, value: { form: "inline", value: raw } };
}

function NeedsCard({ pending, onDone, client, labels: t, locale }: { pending: NeedsPending; onDone: (message: string) => void; client: NeedsClient; labels: NeedsLabels; locale: () => string | undefined }) {
  const [view, setView] = useState<NeedsView | null>(null);
  const [open, setOpen] = useState(false);
  const [values, setValues] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const key = useRef(newKey());

  const expand = () => {
    setOpen(true);
    setError(null);
    client.get(pending.request_id).then(setView).catch((e: unknown) => setError(errText(e)));
  };

  const send = (fields: ResponseField[]) => {
    if (!view) return;
    setBusy(true);
    setError(null);
    client
      .respond(view.request_id, view.revision, fields, key.current)
      .then((outcome) => {
        key.current = newKey();
        onDone(outcomeText(outcome, t));
      })
      .catch((e: unknown) => setError(errText(e)))
      .finally(() => setBusy(false));
  };

  const withdraw = () => {
    setBusy(true);
    client
      .cancel(pending.request_id)
      .then(() => onDone(""))
      .catch((e: unknown) => setError(errText(e) || t.cancelFailed))
      .finally(() => setBusy(false));
  };

  const submitForm = (event: FormEvent) => {
    event.preventDefault();
    if (!view) return;
    send(view.fields.filter((f) => values[f.name] !== undefined && values[f.name] !== "").map((f) => toResponse(f, values[f.name])));
  };

  const answerWith = (answer: Answer) => send([{ name: "answer", value: { form: "inline", value: answer } }]);

  const approvalLike = pending.kind === "effect-approval" || pending.kind === "permission-grant";
  const statusOnly =
    pending.kind === "connect-account" ||
    pending.kind === "manual-action" ||
    pending.kind === "browser-takeover" ||
    pending.kind === "payment-method-setup" ||
    pending.kind === "credential-setup";

  return (
    <article className="needs-card" aria-label={pending.purpose}>
      <div className="needs-card__head">
        <strong className="needs-card__purpose">{pending.purpose}</strong>
        <span className="needs-card__badges">
          <Badge>{kindLabel(pending.kind, t)}</Badge>
          {pending.sensitivity === "sensitive" && <Badge tone="warn">{t.sensitive}</Badge>}
          {pending.sensitivity === "protected" && <Badge tone="warn">{t.protectedLabel}</Badge>}
        </span>
      </div>
      <p className="needs-muted">{t.expires(new Date(pending.expires_at_ms).toLocaleString(locale()))}</p>
      {error !== null && <p className="needs-error" role="alert">{error}</p>}
      {!open && (
        <div className="needs-card__actions">
          <Button size="sm" variant="primary" onClick={expand}>{t.open}</Button>
          <Button size="sm" variant="secondary" disabled={busy} onClick={withdraw}>{t.cancelRequest}</Button>
        </div>
      )}
      {open && view && (
        <>
          {view.needs_step_up && <p className="needs-muted">{t.stepUp}</p>}
          {view.mandate && <MandateCard labels={t} locale={locale} mandate={view.mandate} busy={busy} onConfirm={() => answerWith("once")} />}
          {!view.mandate && approvalLike && <FourAnswerCard labels={t} wide={scopeWideAllowed(view.effect_class)} digest={view.digest} busy={busy} onAnswer={answerWith} />}
          {!view.mandate && !approvalLike && statusOnly && view.fields.length === 0 && (
            <div className="needs-card__actions">
              <Button variant="primary" disabled={busy} onClick={() => answerWith("once")}>
                {pending.kind === "connect-account" ? t.connectDone : t.manualDone}
              </Button>
            </div>
          )}
          {!view.mandate && !approvalLike && view.fields.length > 0 && (
            <form className="needs-form" onSubmit={submitForm}>
              {pending.kind === "private-input" && <p className="needs-muted">{t.privateHandoff}</p>}
              {view.fields.filter((f) => !view.answered.includes(f.name)).map((f) => (
                <FieldInput labels={t} key={f.name} field={f} value={values[f.name] ?? ""} onChange={(v) => setValues((prev) => ({ ...prev, [f.name]: v }))} />
              ))}
              <div className="needs-card__actions">
                <Button type="submit" variant="primary" disabled={busy}>{busy ? t.sending : t.submit}</Button>
              </div>
            </form>
          )}
          <div className="needs-card__actions">
            <Button size="sm" variant="ghost" onClick={() => setOpen(false)}>{t.close}</Button>
            <Button size="sm" variant="secondary" disabled={busy} onClick={withdraw}>{t.cancelRequest}</Button>
          </div>
        </>
      )}
    </article>
  );
}

function ApprovalCard({ item, onDone, client, owner, labels: t }: { item: ApprovalItem; onDone: (message: string) => void; client: NeedsClient; owner: NeedsOwner; labels: NeedsLabels }) {
  const [pin, setPin] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [pinShown, setPinShown] = useState(true);
  const way = owner.way;
  const osAllowed = !owner.pinOnly();

  useEffect(() => {
    let live = true;
    owner.pinOffered().then((offered) => {
      if (live) setPinShown(offered);
    });
    return () => {
      live = false;
    };
  }, []);

  const answer = (choice: Answer) => {
    const viaOs = choice !== "deny" && pin === "" && osAllowed;
    if (choice !== "deny" && pin === "" && !viaOs) {
      setError(t.pinRequired);
      return;
    }
    setBusy(true);
    setError(null);
    (viaOs ? client.approveOwner(item.id, item.digest, choice) : client.approve(item.id, item.digest, choice, pin))
      .then(() => {
        setPin("");
        onDone("");
      })
      .catch((e: unknown) => setError(errText(e)))
      .finally(() => setBusy(false));
  };

  return (
    <article className="needs-card" aria-label={item.summary}>
      <div className="needs-card__head">
        <strong className="needs-card__purpose">{item.summary}</strong>
        <span className="needs-card__badges"><Badge>{item.class}</Badge></span>
      </div>
      {error !== null && <p className="needs-error" role="alert">{error}</p>}
      {pinShown ? (
        <label className="needs-field" htmlFor={`approval-pin-${item.id}`}>
          <span>{t.pinLabel}</span>
          <input id={`approval-pin-${item.id}`} type="password" autoComplete="off" value={pin} onChange={(e) => setPin(e.target.value)} />
          {osAllowed && <span className="needs-muted">{t.osHint(way)}</span>}
        </label>
      ) : (
        <p className="needs-muted">{t.osOnly(way)}</p>
      )}
      <FourAnswerCard labels={t} wide={item.answers.includes("conversation")} digest={item.digest} busy={busy} onAnswer={answer} />
    </article>
  );
}

export function NeedsYouView({ client, owner, labels: t, locale }: {
  client: NeedsClient;
  owner: NeedsOwner;
  labels: NeedsLabels;
  locale: () => string | undefined;
}) {
  const [requests, setRequests] = useState<NeedsPending[]>([]);
  const [approvals, setApprovals] = useState<ApprovalItem[]>([]);
  const [stopped, setStopped] = useState<boolean | null>(false);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const latest = useRef(0);

  const load = useCallback(() => {
    const ticket = ++latest.current;
    client
      .agentState()
      .then((answer) => {
        if (ticket === latest.current) setStopped(answer.stopped === true);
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
        setError(errText(e) || t.loadFailed);
        setLoaded(true);
      });
  }, [client, t]);

  useEffect(() => {
    load();
    const timer = visibleInterval(load, REFRESH_MS);
    return () => clearVisibleInterval(timer);
  }, [load]);

  return (
    <div className="needs-page">
      <div className="needs-page__content">
        <p className="needs-page__intro">{t.intro}</p>
        {error !== null && <p className="needs-error" role="alert">{error}</p>}
        {notice !== null && notice !== "" && <p className="needs-muted" role="status">{notice}</p>}
        {!loaded && error === null && <p className="needs-muted">{t.reading}</p>}
        {stopped !== false && (
          <div className="needs-card" role="status">
            <p>{stopped === null ? t.stopUnknown : t.stopped}</p>
            <div className="needs-card__actions">
              <Button variant="primary" onClick={() => { client.agentResume().then(load).catch((e: unknown) => setError(errText(e))); }}>{t.resume}</Button>
            </div>
          </div>
        )}
        {approvals.length > 0 && <h2>{t.approvalsTitle}</h2>}
        <ul className="needs-list">
          {approvals.map((item) => (
            <li key={item.id}>
              <ApprovalCard client={client} owner={owner} labels={t} item={item} onDone={(message) => { setNotice(message); load(); }} />
            </li>
          ))}
        </ul>
        {loaded && error === null && requests.length === 0 && approvals.length === 0 && <p className="needs-muted">{t.empty}</p>}
        <ul className="needs-list">
          {requests.map((pending) => (
            <li key={pending.request_id}>
              <NeedsCard client={client} labels={t} locale={locale} pending={pending} onDone={(message) => { setNotice(message); load(); }} />
            </li>
          ))}
        </ul>
      </div>
    </div>
  );
}

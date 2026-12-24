// Page side: the rules (whether a field is visible to a person, where a form sends its fields, which password a submitted
// form captures) and the agent a content script runs on top of them. The rules are pure; only startPageAgent touches the
// page. This module has no runtime imports and exports only functions and consts, so an app can build it into a classic
// script.

import type { FieldDescriptor } from "./forms.js";

// What is topmost at the centre of a field: the field itself, something inside it, a label whose control it is, another
// element, or nothing.
export type HitKind = "self" | "inside" | "label" | "other" | "none";

export interface VisibilityFacts {
  inputType: string;
  ariaHidden: boolean;
  display: string;
  visibility: string;
  opacity: string;
  hit: HitKind;
}

// Below this opacity a field is not shown to a person.
export const MIN_VISIBLE_OPACITY = 0.1;

// Visible to a person: shown, not transparent, not hidden from assistive technology, and the topmost thing at its centre
// is the field, part of it, or its label. An overlay or a transparent trap field is not visible.
export function visibleToPerson(facts: VisibilityFacts): boolean {
  if (facts.inputType === "hidden" || facts.ariaHidden) return false;
  if (facts.display === "none" || facts.visibility !== "visible") return false;
  if (Number.parseFloat(facts.opacity) < MIN_VISIBLE_OPACITY) return false;
  return facts.hit === "self" || facts.hit === "inside" || facts.hit === "label";
}

// The origin of a URL, or "" when it does not parse.
export function originOf(url: string): string {
  try {
    return new URL(url).origin;
  } catch {
    return "";
  }
}

// A submit button of a form, as the page reports it: whether it belongs to the form, its type, and its own target.
// `formAction` is the button's resolved target only when it has a formaction attribute, and null when it has none: a
// browser's button.formAction without the attribute is the document's URL, which must never stand in for the form's.
export interface SubmitButton {
  inForm: boolean;
  type: string;
  formAction: string | null;
}

// Where a form sends its fields. Its own action, unless one of its submit buttons names a target on another origin: that
// target is reported in place of the form's, so the core refuses the form. Buttons that are not submits of this form, or
// that name no target of their own, are ignored.
export function submitTargetOf(formAction: string, buttons: readonly SubmitButton[]): string {
  for (const button of buttons) {
    if (!button.inForm || (button.type !== "submit" && button.type !== "image")) continue;
    if (button.formAction === null) continue;
    if (originOf(button.formAction) !== originOf(formAction)) return button.formAction;
  }
  return formAction;
}

// The password a submitted form captures: one password, or two equal ones (sign up with confirmation). `values` are the
// values of the form's usable password fields, in order. Null when the form is not a capture, or the password is empty.
export function capturedPassword(values: readonly string[]): string | null {
  const first = values[0];
  if (first === undefined || first === "" || values.length > 2 || new Set(values).size !== 1) return null;
  return first;
}

// The messages between the page agent and the background controller.
export const PAGE_MESSAGES = {
  lock: "vault:lock",
  lockState: "vault:lockstate",
  describe: "vault:describe",
  write: "vault:write",
  fill: "vault:fill",
  captured: "vault:captured",
} as const;

// The part of the extension's runtime API the page agent uses.
export interface PageRuntime {
  id: string;
  sendMessage(message: unknown): Promise<unknown>;
  onMessage: {
    addListener(
      listener: (message: unknown, sender: { id?: string; tab?: unknown }, respond: (reply: unknown) => void) => boolean | undefined,
    ): void;
  };
}

export interface PageAgentOptions {
  runtime: PageRuntime;
  // Shows or removes the app's lock notice. It is a notice only: no refusal depends on it.
  showBanner: (show: boolean) => void;
  // Static legacy consumers default to capture. Gesture fill installs no submit listener or native-lock polling.
  capture?: boolean;
}

// The extension API the script runs under: Firefox's `browser`, or Chromium's `chrome`. Both are promise-based in MV3.
export function extensionApi<T>(): T {
  const scope = globalThis as unknown as { browser?: T; chrome?: T };
  return (scope.browser ?? scope.chrome) as T;
}

// The types of what an app's content script reaches when the build puts this module ahead of it as `pageRules`.
export interface PageRules {
  originOf: typeof originOf;
  submitTargetOf: typeof submitTargetOf;
  visibleToPerson: typeof visibleToPerson;
  capturedPassword: typeof capturedPassword;
  startPageAgent: typeof startPageAgent;
  pageNotice: typeof pageNotice;
  extensionApi: typeof extensionApi;
}

// The lock notice on a page, as a `showBanner` for startPageAgent. A closed shadow root, styled through the style object
// only (a page's content security policy can block a style element or attribute). It is a notice for the person, not a
// boundary: the page can remove it, and no refusal depends on it. The app gives the words and the style properties.
export function pageNotice(options: { text: string; style: Readonly<Record<string, string>> }): (show: boolean) => void {
  let shownHost: HTMLElement | null = null;
  return (show) => {
    if (!show) {
      shownHost?.remove();
      shownHost = null;
      return;
    }
    if (shownHost?.isConnected) return;
    const host = document.createElement("div");
    const shadow = host.attachShadow({ mode: "closed" });
    const bar = document.createElement("div");
    bar.setAttribute("role", "status");
    bar.textContent = options.text;
    // Nothing the page styles reaches the notice; the app's properties go on top of that reset.
    bar.style.setProperty("all", "initial");
    for (const [name, value] of Object.entries(options.style)) bar.style.setProperty(name, value);
    shadow.append(bar);
    (document.documentElement ?? document).append(host);
    shownHost = host;
  };
}

const PAGE_MAX_FIELDS = 300;
const PAGE_MAX_VALUE_CHARS = 1024;
const SKIPPED_INPUT_TYPES = ["hidden", "submit", "button", "reset", "image", "file", "checkbox", "radio"];

interface FormReport {
  formId: string;
  formAction: string | null;
  fields: FieldDescriptor[];
}

type Answer = { ok: boolean; reason?: string };

// Runs in the top frame of an https page only. It never touches native messaging or the vault: it reports a submitted
// login, describes the page's fields, writes the values the background planned after checking the place is still the
// same, fills a login when told to, and keeps the lock notice.
export function startPageAgent(options: PageAgentOptions): void {
  if (window.top !== window || location.protocol !== "https:") return;
  const runtime = options.runtime;

  // What the background last said: "open", "locked" or "unconfirmed". Until it says "open" nothing is captured; a
  // confirmed "locked" also refuses a fill. The background decides every operation again on its own: this copy only
  // keeps the page side from reading a password it would only be told to throw away.
  let lock: string = "unconfirmed";

  const inputValueSetter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  const formActionGetter = Object.getOwnPropertyDescriptor(HTMLFormElement.prototype, "action")?.get;
  if (!inputValueSetter || !formActionGetter) return;

  // Where the form would send its fields. A submit button may name a target of its own (`formaction`), and one on another
  // origin is reported in place of the form's, so the core refuses it.
  const submitTarget = (form: HTMLFormElement): string => {
    const buttons = Array.from(document.querySelectorAll<HTMLButtonElement | HTMLInputElement>("button, input")).map((el) => ({
      inForm: el.form === form,
      type: el.type,
      formAction: el.hasAttribute("formaction") ? el.formAction : null,
    }));
    return submitTargetOf(String(formActionGetter.call(form)), buttons);
  };

  function setLock(state: string): void {
    lock = state === "open" || state === "locked" ? state : "unconfirmed";
    options.showBanner(lock === "locked");
  }

  // ---- what is visible and writable -----------------------------------------------------------------------------

  // What is topmost at the centre of a field. The size of a fill target is the core's rule (MIN_FILL_SIDE, reported as the
  // box), not this one's. Hidden fields are never read as usable and never written.
  function hitAtCentre(el: HTMLInputElement): HitKind {
    const box = el.getBoundingClientRect();
    const hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
    if (hit === null) return "none";
    if (hit === el) return "self";
    if (el.contains(hit)) return "inside";
    if (hit.closest("label")?.control === el) return "label";
    return "other";
  }

  function shown(el: HTMLInputElement): boolean {
    const style = getComputedStyle(el);
    return visibleToPerson({
      inputType: el.type,
      ariaHidden: el.getAttribute("aria-hidden") === "true",
      display: style.display,
      visibility: style.visibility,
      opacity: style.opacity,
      hit: hitAtCentre(el),
    });
  }

  function usable(el: HTMLInputElement): boolean {
    if (el.disabled || el.readOnly) return false;
    return shown(el);
  }

  // ---- login fill -----------------------------------------------------------------------------------------------

  function setValue(el: HTMLInputElement, value: string): void {
    inputValueSetter?.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  }

  // The background chose the form, the password field and the user name field from its latest description of this
  // document, with the core's guard (cross-origin submit, fill targets, size). This copy confirms only that the same
  // handles still name the same place; it decides no policy of its own.
  function fill(message: Record<string, unknown>): Answer {
    if (lock === "locked") return { ok: false, reason: "locked" };
    if (window.top !== window) return { ok: false, reason: "not_top_frame" };
    // The frame-change defence, last line: the document being filled is still the origin the background checked.
    if (location.origin !== message.origin) return { ok: false, reason: "navigated" };
    if (document.visibilityState !== "visible") return { ok: false, reason: "not_visible" };
    if (
      typeof message.formId !== "string" ||
      typeof message.passwordKey !== "string" ||
      typeof message.username !== "string" ||
      typeof message.password !== "string"
    ) {
      return { ok: false, reason: "bad_message" };
    }
    const password = fieldByKey.get(message.passwordKey);
    if (!password || formOfKey.get(message.passwordKey) !== message.formId) return { ok: false, reason: "stale_field" };
    if (password.type.toLowerCase() !== "password" || !usable(password)) return { ok: false, reason: "field_not_usable" };
    const form = password.form;
    if (form !== null && (!form.isConnected || submitTarget(form) !== formActionSeen.get(message.formId))) {
      return { ok: false, reason: "form_changed" };
    }
    // The user name field is the core's choice: in this form, or for a password in no form, anywhere on the page. A null
    // key, or one that is not a usable field described for this document, writes no name.
    const userKey = typeof message.usernameKey === "string" ? message.usernameKey : null;
    const userField = userKey === null ? undefined : fieldByKey.get(userKey);
    if (userField && usable(userField) && message.username) {
      setValue(userField, message.username);
    }
    setValue(password, message.password);
    return { ok: true };
  }

  // ---- the page's fields, described for the background -----------------------------------------------------------

  // Each field and each form gets a handle that lasts for one description. A write names only handles from the latest
  // description of this same document; the background plans from that description and the core decides every value.
  let counter = 0;
  const handles = new WeakMap<HTMLInputElement, string>();
  let fieldByKey = new Map<string, HTMLInputElement>();
  let formOfKey = new Map<string, string>();
  let formById = new Map<string, HTMLFormElement | null>();
  let formActionSeen = new Map<string, string | null>();

  function handleOf(el: HTMLInputElement): string {
    let key = handles.get(el);
    if (key === undefined) {
      counter += 1;
      key = `field${counter}`;
      handles.set(el, key);
    }
    return key;
  }

  // One control as the core reads it: what the browser reports, no judgement of its own.
  function fieldReport(el: HTMLInputElement): FieldDescriptor {
    const r = el.getBoundingClientRect();
    return {
      key: handleOf(el),
      type: el.type,
      autocomplete: el.getAttribute("autocomplete") ?? "",
      name: el.name,
      id: el.id,
      visible: shown(el),
      enabled: !el.disabled && !el.readOnly,
      box: { x: r.left, y: r.top, width: r.width, height: r.height },
      inOpenShadowRoot: false,
    };
  }

  function describe(): { viewport: { width: number; height: number }; forms: FormReport[]; documentOrder: string[] } {
    fieldByKey = new Map();
    formOfKey = new Map();
    formById = new Map();
    formActionSeen = new Map();
    const formIds = new Map<HTMLFormElement, string>();
    Array.from(document.forms).forEach((form, index) => {
      const formId = `form${index}`;
      formIds.set(form, formId);
      formById.set(formId, form);
      formActionSeen.set(formId, submitTarget(form));
    });
    formById.set("document", null);
    formActionSeen.set("document", null);
    const groups = new Map<string, FormReport>();
    const order: string[] = [];
    const inputs = Array.from(document.querySelectorAll("input")).filter((el) => !SKIPPED_INPUT_TYPES.includes(el.type));
    for (const el of inputs.slice(0, PAGE_MAX_FIELDS)) {
      // "document" is the formId of the fields in no form (the core's FORMLESS_FORM_ID).
      const formId = (el.form ? formIds.get(el.form) : undefined) ?? "document";
      const field = fieldReport(el);
      fieldByKey.set(field.key, el);
      formOfKey.set(field.key, formId);
      order.push(field.key);
      let group = groups.get(formId);
      if (!group) {
        group = { formId, formAction: formActionSeen.get(formId) ?? null, fields: [] };
        groups.set(formId, group);
      }
      group.fields.push(field);
    }
    return {
      viewport: { width: window.innerWidth, height: window.innerHeight },
      forms: Array.from(groups.values()),
      documentOrder: order,
    };
  }

  // ---- the values the background planned ------------------------------------------------------------------------

  // Refuses the whole write when any step is not still a usable field of that form: nothing is half filled.
  function write(message: Record<string, unknown>): Answer {
    if (lock === "locked") return { ok: false, reason: "locked" };
    if (location.origin !== message.origin) return { ok: false, reason: "navigated" };
    if (document.visibilityState !== "visible") return { ok: false, reason: "not_visible" };
    if (typeof message.formId !== "string" || !Array.isArray(message.steps) || message.steps.length === 0) {
      return { ok: false, reason: "bad_message" };
    }
    if (message.steps.length > PAGE_MAX_FIELDS) return { ok: false, reason: "bad_message" };
    const formId = message.formId;
    const form = formById.get(formId);
    if (form === undefined) return { ok: false, reason: "stale_form" };
    if (form !== null && (!form.isConnected || submitTarget(form) !== formActionSeen.get(formId))) {
      return { ok: false, reason: "form_changed" };
    }
    const planned: Array<[HTMLInputElement, string]> = [];
    for (const step of message.steps as unknown[]) {
      if (typeof step !== "object" || step === null) return { ok: false, reason: "bad_message" };
      const { fieldKey, value } = step as Record<string, unknown>;
      if (typeof fieldKey !== "string" || typeof value !== "string" || value.length > PAGE_MAX_VALUE_CHARS) {
        return { ok: false, reason: "bad_message" };
      }
      const el = fieldByKey.get(fieldKey);
      if (!el || formOfKey.get(fieldKey) !== formId) return { ok: false, reason: "stale_field" };
      if (!usable(el)) return { ok: false, reason: "field_not_usable" };
      planned.push([el, value]);
    }
    for (const [el, value] of planned) setValue(el, value);
    return { ok: true };
  }

  runtime.onMessage.addListener((raw, sender, sendResponse) => {
    // Only this extension's background, never a page (a page cannot reach this listener) and never another extension.
    if (sender.id !== runtime.id || sender.tab || typeof raw !== "object" || raw === null) return undefined;
    const message = raw as Record<string, unknown>;
    if (message.type === PAGE_MESSAGES.lock) {
      setLock(typeof message.state === "string" ? message.state : "unconfirmed");
      return undefined;
    }
    if (message.type === PAGE_MESSAGES.describe) {
      sendResponse(lock === "locked" ? { ok: false, reason: "locked" } : { ok: true, result: describe() });
      return undefined;
    }
    if (message.type === PAGE_MESSAGES.write) {
      sendResponse(write(message));
      return undefined;
    }
    if (message.type !== PAGE_MESSAGES.fill) return undefined;
    if (typeof message.origin !== "string" || typeof message.password !== "string" || typeof message.username !== "string") {
      sendResponse({ ok: false, reason: "bad_message" });
      return undefined;
    }
    sendResponse(fill(message));
    return undefined;
  });

  if (options.capture === false) return;

  // ---- capture --------------------------------------------------------------------------------------------------

  // Report a submitted login. Only real user submissions count: a page cannot forge a trusted event. Nothing is read
  // unless the background has said "open"; the background asks the engine again before it keeps anything.
  document.addEventListener(
    "submit",
    (event) => {
      if (lock !== "open" || !event.isTrusted || !(event.target instanceof HTMLFormElement)) return;
      const form = event.target;
      const passwords = Array.from(form.querySelectorAll<HTMLInputElement>('input[type="password"]')).filter(
        (el) => el.value && usable(el),
      );
      const values = passwords.map((el) => el.value);
      // One password (sign in), or two equal ones (sign up with confirmation).
      const captured = capturedPassword(values);
      const first = passwords[0];
      if (captured === null || first === undefined) return;
      // The submitted form as the core reads it. The background chooses the user name from this description and keeps only
      // the one text value the core names; the other typed values are dropped with the message.
      const scoped = Array.from(form.querySelectorAll("input"))
        .filter((el) => !SKIPPED_INPUT_TYPES.includes(el.type))
        .slice(0, PAGE_MAX_FIELDS);
      const texts: Record<string, string> = {};
      for (const el of scoped) {
        if ((el.type === "text" || el.type === "email" || el.type === "tel") && el.value.length <= PAGE_MAX_VALUE_CHARS) {
          texts[handleOf(el)] = el.value;
        }
      }
      runtime
        .sendMessage({
          type: PAGE_MESSAGES.captured,
          password: captured,
          passwordKey: handleOf(first),
          viewport: { width: window.innerWidth, height: window.innerHeight },
          fields: scoped.map((el) => fieldReport(el)),
          documentOrder: scoped.map((el) => handleOf(el)),
          values: texts,
        })
        .catch(() => {});
    },
    true,
  );

  // Learn the state for the notice and for capture. The background asks the engine if it has no recent answer.
  runtime.sendMessage({ type: PAGE_MESSAGES.lockState }).then(
    (reply) => {
      const r = reply as { ok?: unknown; result?: { state?: unknown } } | undefined;
      setLock(r && r.ok === true && typeof r.result?.state === "string" ? r.result.state : "unconfirmed");
    },
    () => setLock("unconfirmed"),
  );
}

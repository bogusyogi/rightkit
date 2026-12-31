// The page side: the agent a content script runs. It reads facts from the DOM and writes values into it, and nothing more;
// what the facts mean is decided in the background by the core (a page's content security policy can stop WebAssembly
// here). At the moment of a write it only compares what it sees with what the background judged. This module has no runtime
// imports and exports only functions and consts, so an app can build it into a classic script.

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

type HitSnapshot = { present: boolean; same: boolean; inside: boolean; label: boolean };
type Facts = {
  type: string;
  disabled: boolean;
  readOnly: boolean;
  ariaHidden: boolean;
  display: string;
  visibility: string;
  opacity: string;
  hit: HitSnapshot;
};
type PlaceSnapshot = { locked: boolean; topFrame: boolean; origin: string; visibility: string };
// Opaque stamps built by the core in Rust; compared mechanically here at write time.
type Expect = { place: string; form: string | null; formStamp: string | null; stamps: Record<string, string>; passwords?: Record<string, string> };
type FieldSnapshot = { formId: string | null; facts: Facts | null };
type WriteSnapshot = {
  place: PlaceSnapshot;
  formKnown: boolean;
  formConnected: boolean | null;
  formSnapshot: string | null;
  describedForm: string | null;
  fields: Record<string, FieldSnapshot>;
};
type Answer = { ok: boolean; snapshot?: WriteSnapshot; reason?: string };

// Runs in the top frame of an https page only. It never touches native messaging or the vault.
export function startPageAgent(options: PageAgentOptions): void {
  if (window.top !== window || location.protocol !== "https:") return;
  const runtime = options.runtime;

  // What the background last said. It decides every operation again on its own: this copy only keeps the page side from
  // reading a password it would only be told to throw away.
  let lock = "unconfirmed";

  const inputValueSetter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  const formActionGetter = Object.getOwnPropertyDescriptor(HTMLFormElement.prototype, "action")?.get;
  if (!inputValueSetter || !formActionGetter) return;

  function setLock(state: string): void {
    lock = state;
    options.showBanner(lock === "locked");
  }

  // ---- mechanical DOM reading -----------------------------------------------------------------------------------

  function placeOf(): PlaceSnapshot {
    return {
      locked: lock === "locked",
      topFrame: window.top === window,
      origin: location.origin,
      visibility: document.visibilityState,
    };
  }

  function placeStamp(p: PlaceSnapshot): string {
    return JSON.stringify([p.locked, p.topFrame, p.origin, p.visibility]);
  }

  // Raw DOM hit-test booleans at the centre of a field; classified in Rust (`classify_hit`).
  function hitAtCentre(el: HTMLInputElement): HitSnapshot {
    const box = el.getBoundingClientRect();
    const hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
    const labelEl = hit && typeof hit.closest === "function" ? hit.closest("label") : null;
    return {
      present: hit !== null,
      same: hit === el,
      inside: hit !== null && el.contains(hit),
      label: labelEl !== null && (labelEl as HTMLLabelElement).control === el,
    };
  }

  // What can make a field transparent: the opacity and filter of the field and of everything it is drawn inside (a slot
  // and its shadow host included). Only gathered here; the core judges the list.
  function transparencyOf(el: Element): string {
    const seen: string[] = [];
    let node: Element | null = el;
    while (node) {
      const style = getComputedStyle(node);
      seen.push(style.opacity);
      if (style.filter && style.filter !== "none") seen.push(style.filter);
      node = node.assignedSlot ?? node.parentElement ?? (node.getRootNode?.() as Partial<ShadowRoot> | undefined)?.host ?? null;
    }
    return seen.join(";");
  }

  function factsOf(el: HTMLInputElement): Facts {
    const style = getComputedStyle(el);
    return {
      type: el.type,
      disabled: el.disabled,
      readOnly: el.readOnly,
      ariaHidden: el.getAttribute("aria-hidden") === "true",
      display: style.display,
      visibility: style.visibility,
      opacity: transparencyOf(el),
      hit: hitAtCentre(el),
    };
  }

  function factsStamp(f: Facts): string {
    return JSON.stringify([
      f.type, f.disabled, f.readOnly, f.ariaHidden, f.display, f.visibility, f.opacity,
      f.hit.present, f.hit.same, f.hit.inside, f.hit.label,
    ]);
  }

  // Where a form says it sends its fields: its action, then each of its buttons' type and own target.
  function submitSnapshot(form: HTMLFormElement): string {
    const buttons = Array.from(document.querySelectorAll<HTMLButtonElement | HTMLInputElement>("button, input"))
      .filter((el) => el.form === form)
      .map((el) => [el.type, el.hasAttribute("formaction") ? el.formAction : null]);
    return JSON.stringify([String(formActionGetter?.call(form)), ...buttons]);
  }

  function formStamp(form: HTMLFormElement | null): string | null {
    return form ? JSON.stringify([form.isConnected, submitSnapshot(form)]) : null;
  }

  // Each field gets a handle that lasts for one description. A write names only handles from the latest description of
  // this same document.
  let counter = 0;
  const handles = new WeakMap<HTMLInputElement, string>();
  let fieldByKey = new Map<string, HTMLInputElement>();
  let formOfKey = new Map<string, string>();
  let formById = new Map<string, HTMLFormElement | null>();

  function handleOf(el: HTMLInputElement): string {
    let key = handles.get(el);
    if (key === undefined) {
      counter += 1;
      key = `field${counter}`;
      handles.set(el, key);
    }
    return key;
  }

  function fieldReport(el: HTMLInputElement, formId: string) {
    const r = el.getBoundingClientRect();
    return {
      key: handleOf(el),
      formId,
      autocomplete: el.getAttribute("autocomplete") ?? "",
      name: el.name,
      id: el.id,
      tabIndex: el.tabIndex,
      box: { x: r.left, y: r.top, width: r.width, height: r.height },
      facts: factsOf(el),
    };
  }

  const viewport = () => ({ width: window.innerWidth, height: window.innerHeight });

  // The submit snapshots and canonical form stamps of the latest description.
  let describedSnapshots: Record<string, string | null> = {};
  let describedStamps: Record<string, string | null> = {};

  function describe() {
    fieldByKey = new Map();
    formOfKey = new Map();
    formById = new Map([["document", null]]);
    const formIds = new Map<HTMLFormElement, string>();
    const forms: Record<string, string> = {};
    const snapshots: Record<string, string | null> = { document: null };
    const stamps: Record<string, string | null> = { document: null };
    Array.from(document.forms).forEach((form, index) => {
      const formId = `form${index}`;
      const snapshot = submitSnapshot(form);
      formIds.set(form, formId);
      formById.set(formId, form);
      forms[formId] = snapshot;
      snapshots[formId] = snapshot;
      stamps[formId] = JSON.stringify([form.isConnected, snapshot]);
    });
    const fields = Array.from(document.querySelectorAll("input")).map((el) => {
      // "document" is the formId of the fields in no form.
      const field = fieldReport(el, (el.form ? formIds.get(el.form) : undefined) ?? "document");
      fieldByKey.set(field.key, el);
      formOfKey.set(field.key, field.formId);
      return field;
    });
    describedSnapshots = snapshots;
    describedStamps = stamps;
    // Each text area and list with its form, and where the page is: the core judges a user name step by both.
    const otherControls = Array.from(document.querySelectorAll<HTMLTextAreaElement | HTMLSelectElement>("textarea, select"))
      .map((el) => {
        const style = getComputedStyle(el);
        const r = el.getBoundingClientRect();
        return {
          formId: (el.form ? formIds.get(el.form) : undefined) ?? "document",
          tabIndex: el.tabIndex,
          box: { width: r.width, height: r.height },
          facts: { display: style.display, visibility: style.visibility, opacity: transparencyOf(el), ariaHidden: el.getAttribute("aria-hidden") === "true" },
        };
      });
    const documentOrder = fields.map((field) => field.key);
    return { viewport: viewport(), forms, fields, documentOrder, otherControls, address: location.href };
  }

  // ---- mechanical DOM writes ------------------------------------------------------------------------------------

  function setValue(el: HTMLInputElement, value: string): void {
    inputValueSetter?.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  }

  function writeSnapshot(place: PlaceSnapshot, formId: string, keys: readonly string[]): WriteSnapshot {
    const formKnown = formById.has(formId);
    const form = formById.get(formId) ?? null;
    const fields: Record<string, FieldSnapshot> = {};
    for (const key of keys) {
      const el = fieldByKey.get(key);
      fields[key] = { formId: formOfKey.get(key) ?? null, facts: el ? factsOf(el) : null };
    }
    return {
      place,
      formKnown,
      formConnected: form ? form.isConnected : null,
      formSnapshot: form ? submitSnapshot(form) : null,
      describedForm: describedSnapshots[formId] ?? null,
      fields,
    };
  }

  function fieldStampMatches(el: HTMLInputElement | undefined, key: string, formId: string, expect: Expect | undefined): boolean {
    if (!el || formOfKey.get(key) !== formId) return false;
    const wanted = expect?.stamps?.[key];
    return typeof wanted === "string" && factsStamp(factsOf(el)) === wanted;
  }

  // Applies every step only when every opaque stamp Rust built still matches the live DOM; never decides partial fills.
  function applySteps(
    formId: string,
    steps: readonly { fieldKey: string; value: string }[],
    expect: Expect | undefined,
  ): Answer {
    const place = placeOf();
    const keys = steps.map((step) => step.fieldKey);
    const form = formById.get(formId) ?? null;
    const currentForm = formStamp(form);
    const placeOk = typeof expect?.place === "string" && placeStamp(place) === expect.place;
    const formOk = formById.has(formId) && currentForm === describedStamps[formId] && currentForm === expect?.formStamp;
    const planned: Array<[HTMLInputElement, string]> = [];
    let fieldsOk = true;
    for (const { fieldKey, value } of steps) {
      const el = fieldByKey.get(fieldKey);
      if (!el || !fieldStampMatches(el, fieldKey, formId, expect)) {
        fieldsOk = false;
        break;
      }
      planned.push([el, value]);
    }
    if (!placeOk || !formOk || !fieldsOk) return { ok: false, snapshot: writeSnapshot(place, formId, keys) };
    // Where the core named the password fields it judged, any other or changed one stops the write, in this same turn.
    const judged = expect?.passwords;
    if (judged && Array.from(document.querySelectorAll("input")).some((el) => el.type === "password" && factsStamp(factsOf(el)) !== judged[handleOf(el)])) {
      return { ok: false, reason: "binding_changed" };
    }
    for (const [el, value] of planned) setValue(el, value);
    return { ok: true };
  }

  function fill(message: Record<string, unknown>): Answer {
    const { formId, passwordKey, usernameKey, username, password, steps, expect } = message as {
      formId: string;
      passwordKey: string;
      usernameKey: string | null;
      username: string;
      password: string;
      steps?: { fieldKey: string; value: string }[];
      expect: Expect;
    };
    const plannedSteps =
      steps ??
      (usernameKey !== null && username
        ? [
            { fieldKey: usernameKey, value: username },
            { fieldKey: passwordKey, value: password },
          ]
        : [{ fieldKey: passwordKey, value: password }]);
    return applySteps(formId, plannedSteps, expect);
  }

  function write(message: Record<string, unknown>): Answer {
    const { formId, steps, expect } = message as { formId: string; steps: { fieldKey: string; value: string }[]; expect: Expect };
    return applySteps(formId, steps, expect);
  }

  runtime.onMessage.addListener((raw, sender, sendResponse) => {
    // Only this extension's background, never a page (a page cannot reach this listener) and never another extension.
    if (sender.id !== runtime.id || sender.tab || typeof raw !== "object" || raw === null) return undefined;
    const message = raw as Record<string, unknown>;
    if (message.type === PAGE_MESSAGES.lock) setLock(String(message.state));
    else if (message.type === PAGE_MESSAGES.describe) {
      sendResponse(
        lock === "locked"
          ? { ok: false, snapshot: { place: placeOf(), formKnown: false, formConnected: null, formSnapshot: null, describedForm: null, fields: {} } }
          : { ok: true, result: describe() },
      );
    } else if (message.type === PAGE_MESSAGES.write) sendResponse(write(message));
    else if (message.type === PAGE_MESSAGES.fill) sendResponse(fill(message));
    return undefined;
  });

  if (options.capture === false) return;

  // ---- capture --------------------------------------------------------------------------------------------------

  // What the person did, which only the browser can make trusted: no script of the page raises a trusted key, pointer or
  // paste event. The core judges what it means for a capture.
  const RECENT_MS = 5_000;
  let acted = -Infinity;
  // Forms typed or pasted into since their last capture.
  const typed = new WeakSet<HTMLFormElement>();
  for (const name of ["keydown", "pointerdown", "paste", "drop"]) {
    document.addEventListener(
      name,
      (event) => {
        if (!event.isTrusted) return;
        acted = performance.now();
        const form = name !== "pointerdown" && event.target instanceof HTMLInputElement ? event.target.form : null;
        if (form) typed.add(form);
      },
      true,
    );
  }

  // Report every trusted submit while open. Input-type filtering and capture judgement happen in Rust (`judge_capture`).
  document.addEventListener(
    "submit",
    (event) => {
      if (lock !== "open" || !event.isTrusted || !(event.target instanceof HTMLFormElement)) return;
      const inputs = Array.from(event.target.querySelectorAll("input"));
      if (inputs.length === 0) return;
      const values: Record<string, string> = {};
      for (const el of inputs) values[handleOf(el)] = el.value;
      runtime
        .sendMessage({
          type: PAGE_MESSAGES.captured,
          viewport: viewport(),
          fields: inputs.map((el) => fieldReport(el, "submitted")),
          values,
          // Whether the person had just clicked or typed on the page, and whether they typed in this form.
          activated: globalThis.navigator?.userActivation?.isActive ?? performance.now() - acted < RECENT_MS,
          typed: typed.delete(event.target),
        })
        .catch(() => {});
    },
    true,
  );

  // Learn the state for the notice and for capture. The background asks the engine if it has no recent answer.
  runtime.sendMessage({ type: PAGE_MESSAGES.lockState }).then(
    (reply) => {
      const r = reply as { ok?: unknown; result?: { state?: unknown } } | undefined;
      setLock(r && r.ok === true ? String(r.result?.state) : "unconfirmed");
    },
    () => setLock("unconfirmed"),
  );
}

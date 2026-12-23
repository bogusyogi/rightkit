import { boxOf } from "./check.mjs";

export class UserActive extends Error {}

const collapse = (text) => (text ?? "").split(/\s+/).filter(Boolean).join(" ");
const boxObject = (box) => (box ? { x: box[0], y: box[1], width: box[2], height: box[3] } : null);
const flag = (text) => (text === "true" ? true : text === "false" ? false : null);

function parseSelector(text) {
  const plain = { name: text, filters: [] };
  const at = [...text].findIndex((c) => c === "[");
  for (let i = at; i >= 0; i = text.indexOf("[", i + 1)) {
    const filters = [];
    const rest = text.slice(i).replace(/\[([A-Za-z_][\w.:-]*)=(?:"([^"]*)"|'([^']*)'|([^\]]*))\]/gy, (_, key, a, b, c) => {
      filters.push([key, a ?? b ?? c.trim()]);
      return "";
    });
    if (rest === "" && filters.length) return { name: text.slice(0, i), filters };
  }
  return plain;
}

function css(selector) {
  const { name, filters } = parseSelector(selector);
  return name + filters.map(([key, value]) => `[${key}="${value.replaceAll("\\", "\\\\").replaceAll('"', '\\"')}"]`).join("");
}

function pickOf(p) {
  const given = ["selector", "text", "role"].filter((key) => p[key] !== undefined);
  if (given.length > 1) throw new Error("name one of selector, text or role");
  return given.length ? { kind: given[0], value: p[given[0]], name: p.name } : undefined;
}

const describe = (pick) => `${pick.kind} \`${pick.value}\`${pick.kind === "role" && pick.name ? ` named \`${pick.name}\`` : ""}`;

function locator(pick) {
  if (pick.kind === "selector") return { selector: css(pick.value) };
  if (pick.kind === "text") return { text: pick.value };
  return { role: { role: pick.value, ...(pick.name !== undefined && { name: pick.name }) } };
}

function nativeElement(node, shown) {
  const attrs = Object.fromEntries((node.description ?? "").split("\n").filter((line) => line.indexOf("=") > 0)
    .map((line) => [line.slice(0, line.indexOf("=")).trim(), line.slice(line.indexOf("=") + 1).replace(/\r+$/, "")]));
  const box = node.frame ? boxOf(node.frame) : undefined;
  const enabled = node.enabled !== false;
  const value = typeof node.value === "string" ? node.value : null;
  const name = node.name ?? "";
  return {
    id: node.identifier ?? "", node: node.id ?? null, role: node.role ?? "", name, text: name || (value ?? ""), value,
    visible: shown && box !== undefined && box[2] > 0 && box[3] > 0, enabled, disabled: !enabled,
    box: boxObject(box), rect: box ?? null, attrs, truncated: false,
    state: { checked: flag(attrs.checked), disabled: !enabled, value, open: null, focused: flag(attrs.focused) },
  };
}

function flatten(node, shown, out = []) {
  out.push(nativeElement(node, shown));
  for (const child of node.children ?? []) flatten(child, shown, out);
  return out;
}

function webNode(node) {
  const box = Array.isArray(node.rect) && node.rect.length === 4 ? node.rect : undefined;
  const disabled = node.disabled === true;
  const checked = typeof node.checked === "boolean" ? node.checked : null;
  return {
    id: "", role: node.role ?? "", name: node.name ?? "", text: node.name ?? "", value: null,
    visible: box !== undefined && box[2] > 0 && box[3] > 0, enabled: !disabled, disabled, checked,
    box: boxObject(box), rect: node.rect ?? [], attrs: {}, truncated: false,
    state: { checked, disabled, value: null, open: null, focused: null },
  };
}

function webElement(match) {
  const { checked = null, disabled = null, value = null, open = null, focused = null } = match.state ?? {};
  return {
    id: match.attrs?.id ?? "", text: match.text ?? "", visible: match.visible ?? false, box: match.box ?? null, attrs: match.attrs ?? null,
    state: { checked, disabled, value, open, focused }, truncated: match.truncated ?? false, ...(match.style && { style: match.style }),
  };
}

function nativeMatches(element, pick) {
  if (pick.kind === "text") return [element.name, element.value].some((text) => collapse(text) === collapse(pick.value));
  if (pick.kind === "role")
    return element.role.toLowerCase() === pick.value.trim().toLowerCase() && (pick.name === undefined || collapse(element.name) === collapse(pick.name));
  const { name, filters } = parseSelector(pick.value);
  const attribute = (key) => element.attrs[key] ?? (["name", "role", "value", "text"].includes(key) ? element[key] : undefined);
  return (name === "" || element.id === name) && filters.every(([key, value]) => attribute(key) === value);
}

const need = (p, key) => {
  if (p[key] === undefined) throw new Error(`the step needs ${key}`);
  return p[key];
};

export class Ui {
  constructor(session) {
    this.session = session;
  }

  label(p) {
    const label = (p.target ?? "").trim();
    return label === "" || label === "webview" ? undefined : label;
  }

  on(p, extra) {
    return { ...(p.window && { window: p.window }), ...extra };
  }

  async elements(p, label) {
    const reply = await this.session.order("ax", label ? { target: label } : this.on(p, {}));
    const elements = label ? (reply.tree ? flatten(reply.tree, reply.visible ?? false) : []) : (reply.nodes ?? []).map(webNode);
    return { reply, elements };
  }

  async ui_dom(p) {
    const pick = pickOf(p);
    if (!pick) throw new Error("the step needs selector, text or role");
    const label = this.label(p);
    if (!label) {
      const reply = await this.session.order("dom", this.on(p, { ...locator(pick), all: p.all ?? false, ...(p.styles && { styles: p.styles }) }));
      return { target: "webview", count: reply.count, elements: (reply.matches ?? []).map(webElement) };
    }
    if (p.styles) throw new Error("a native window has no computed style");
    const hits = (await this.elements(p, label)).elements.filter((element) => nativeMatches(element, pick));
    return { target: label, count: hits.length, elements: p.all ? hits : hits.slice(0, 1) };
  }

  async ui_ax(p) {
    const { reply, elements } = await this.elements(p, this.label(p));
    return { target: reply.target ?? "webview", visible: reply.visible, frame: reply.frame, truncated: reply.truncated, count: elements.length, elements, nodes: elements };
  }

  async ui_assert_ax(p) {
    const { elements } = await this.elements(p, this.label(p));
    const wanted = {
      role: (e) => e.role.toLowerCase() === p.role.toLowerCase(),
      name: (e) => collapse(e.name) === collapse(p.name),
      name_contains: (e) => collapse(e.name).includes(collapse(p.name_contains)),
      named: (e) => (collapse(e.name) !== "") === p.named,
      disabled: (e) => e.disabled === p.disabled,
    };
    const matches = elements.filter((e) => Object.keys(wanted).every((key) => p[key] === undefined || wanted[key](e)));
    const [min, max] = [p.min_count ?? 1, p.max_count ?? Infinity];
    if (matches.length < min || matches.length > max)
      throw new Error(`expected ${min} to ${max} nodes, found ${matches.length} among ${elements.map((e) => `${e.role}:'${collapse(e.name)}'`).slice(0, 40).join(", ")}`);
    return { count: matches.length, matches };
  }

  async ui_wait(p) {
    if (this.label(p)) throw new Error("ui_wait is for the webview; poll a native window with until_timeout_s");
    const pick = pickOf(p);
    if (!pick) throw new Error("the step needs selector, text or role");
    const reply = await this.session.order("wait", this.on(p, {
      ...locator(pick), state: p.state ?? "present", timeoutMs: Math.round((p.timeout_s ?? 10) * 1000),
      ...(p.poll_ms && { intervalMs: p.poll_ms }), ...(p.finish_animations && { finishHiddenAnimations: true }),
      ...(p.equals !== undefined && { equals: p.equals }), ...(p.attribute && { name: p.attribute }), ...(p.non_empty && { nonEmpty: true }),
    }));
    if (!reply.matched) throw new Error(`${describe(pick)} did not become ${p.state ?? "present"}: ${JSON.stringify(reply.error ?? null)}`);
    return { matched: true, which: reply.which, elapsed_ms: reply.elapsedMs };
  }

  async point(p, fallback) {
    const pick = pickOf(p);
    if (!pick) return fallback ? [p.x ?? fallback, p.y ?? fallback] : [need(p, "x"), need(p, "y")];
    const reply = await this.session.order("dom", this.on(p, { ...locator(pick), all: false }));
    if (reply.count !== 1) throw new Error(`${describe(pick)} matched ${reply.count} elements, not one`);
    const box = boxOf(reply.matches[0].box);
    if (!box || box[2] <= 0 || box[3] <= 0) throw new Error(`${describe(pick)} has no visible box`);
    return [box[0] + box[2] / 2, box[1] + box[3] / 2];
  }

  async native(label, action, p, pick, extra = {}) {
    let target;
    let element = null;
    if (pick) {
      const hits = (await this.elements(p, label)).elements.filter((e) => nativeMatches(e, pick));
      if (!hits.length) throw new Error(`${describe(pick)} matched no element of native window ${label}`);
      if (p.index === undefined && hits.length > 1) throw new Error(`${describe(pick)} matched ${hits.length} elements of ${label}; add index or narrow it`);
      element = hits[p.index ?? 0];
      if (!element) throw new Error(`index ${p.index} is past the ${hits.length} matches of ${describe(pick)}`);
      if (pick.kind === "selector" && !parseSelector(pick.value).filters.length && p.index === undefined && element.id) target = element.id;
      else {
        if (!element.rect || element.rect[2] <= 0 || element.rect[3] <= 0) throw new Error(`${describe(pick)} has no box on screen`);
        target = { x: element.rect[0] + element.rect[2] / 2, y: element.rect[1] + element.rect[3] / 2 };
      }
    } else if (p.x !== undefined || p.y !== undefined) {
      target = { x: need(p, "x"), y: need(p, "y") };
      element = target;
    }
    const reply = await this.session.order("native_input", { label, action, ...(target !== undefined && { target }), ...extra });
    if (reply?.code === "user_active") throw new UserActive(`${action} on ${label} was not sent because the owner is using the computer (${reply.reason}, idle ${reply.idle_ms} ms)`);
    return { ok: true, target: label, element, reply };
  }

  async ui_click(p) {
    const label = this.label(p);
    const pick = pickOf(p);
    if (label) {
      if (!pick && p.x === undefined) throw new Error("a native click needs selector, text, role, or x and y");
      if ((p.count ?? 1) !== 1 || p.modifiers) throw new Error("a native click is one click of one button");
      const plain = (p.button ?? "left") === "left" && !p.requires_idle;
      return this.native(label, "click", p, pick, plain ? {} : { button: p.button ?? "left", ...(p.requires_idle && { requires_idle: true }) });
    }
    const at = pick ? locator(pick) : { x: need(p, "x"), y: need(p, "y") };
    await this.session.order("click", this.on(p, { ...at, button: p.button ?? "left", count: p.count ?? 1, ...(p.modifiers && { modifiers: p.modifiers }) }));
    return { ok: true, target: "webview", locator: pick ? describe(pick) : at };
  }

  async ui_move(p) {
    const label = this.label(p);
    if (label) return this.native(label, "move", p, pickOf(p));
    const [x, y] = await this.point(p);
    await this.session.order("move", this.on(p, { x, y }));
    return { ok: true, target: "webview", x, y };
  }

  async ui_wheel(p) {
    if (this.label(p)) throw new Error("ui_wheel drives the webview");
    const [x, y] = await this.point(p, 100);
    await this.session.order("wheel", this.on(p, { x, y, dx: p.dx ?? 0, dy: p.dy ?? 0 }));
    return { ok: true, target: "webview", x, y };
  }

  async ui_drag(p) {
    if (this.label(p)) throw new Error("ui_drag drives the webview");
    const from = await this.point({ window: p.window, selector: p.from_selector, x: p.x1, y: p.y1 });
    const to = await this.point({ window: p.window, selector: p.to_selector, x: p.x2, y: p.y2 });
    await this.session.order("drag", this.on(p, { x1: from[0], y1: from[1], x2: to[0], y2: to[1], steps: p.steps ?? 12 }));
    return { from, to };
  }

  async ui_key(p) {
    const label = this.label(p);
    const key = need(p, "key");
    if (label && key.trim().length > 1 && key.includes("+")) {
      if (p.selector || p.requires_idle === false) throw new Error("a native chord goes to the system while the owner is idle, not to an element");
      return this.native(label, "chord", {}, undefined, { key, requires_idle: true });
    }
    const pick = p.selector === undefined ? undefined : { kind: "selector", value: p.selector };
    if (label) return this.native(label, "key", p, pick, { key });
    await this.session.order("key", this.on(p, { key }));
    return { ok: true, target: "webview" };
  }

  async ui_type(p) {
    const label = this.label(p);
    const text = need(p, "text");
    const pick = p.selector === undefined ? undefined : { kind: "selector", value: p.selector };
    if (label) return this.native(label, "type", p, pick, { text });
    if (pick) throw new Error("ui_type types into the focused element of the webview; click it first");
    await this.session.order("type", this.on(p, { text }));
    return { ok: true, target: "webview" };
  }

  async ui_command(p) {
    if (p.name === "focus") return this.session.order("focus", this.on(p, {}));
    if (p.name !== "set_viewport") throw new Error(`${p.name} is not an order of the owner door`);
    const reply = await this.session.order("set_viewport", this.on(p, { width: p.args.width, height: p.args.height }));
    if (reply.settled !== true || reply.placementTimedOut !== false) throw new Error(`the viewport did not settle: ${JSON.stringify(reply)}`);
    return { innerWidth: reply.innerWidth ?? reply.width, innerHeight: reply.innerHeight ?? reply.height };
  }

  ui_timing(p) {
    return this.session.order("timing", this.on(p, {}));
  }

  ui_screenshot(p, stepNumber) {
    return this.session.shot(p.name ?? `shot-${String(stepNumber).padStart(2, "0")}`, this.label(p), p.window, p.mask);
  }
}

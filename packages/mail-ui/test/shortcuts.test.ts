// The mail bindings on the shared registry: what is listed, what fires, and what must not fire while typing.
import test from "node:test";
import assert from "node:assert/strict";
import { createShortcutRegistry } from "@rightkit/react-shell";
import { APP_SWITCHER_VIEW_BY_ID, SHORTCUT_GROUPS, SHORTCUT_META, isTypingTarget, shortcutDef } from "../src/lib/shortcuts";

type KeyInit = { key: string; ctrlKey?: boolean; shiftKey?: boolean; target?: unknown };
const press = (registry: ReturnType<typeof createShortcutRegistry>, init: KeyInit) =>
  registry.handle({
    key: init.key,
    code: "",
    ctrlKey: init.ctrlKey ?? false,
    metaKey: false,
    altKey: false,
    shiftKey: init.shiftKey ?? false,
    target: init.target ?? null,
    isComposing: false,
    defaultPrevented: false,
    preventDefault() {},
  } as unknown as KeyboardEvent);

function registryWith(ids: string[], extra: { allowInInput?: boolean } = {}) {
  const registry = createShortcutRegistry({ platform: "windows", sequenceTimeout: 1200 });
  const fired: string[] = [];
  for (const id of ids) registry.register(shortcutDef(id, () => void fired.push(id), extra));
  return { registry, fired };
}

const APPS = ["switchToMail", "switchToCalendar", "switchToDrive", "switchToContacts", "switchToTasks", "switchToMeet"];

test("every binding has a unique id, a chord, a label and a declared group", () => {
  for (const m of SHORTCUT_META) {
    assert.ok(m.id && m.chord.length && m.label, m.id);
    assert.ok((SHORTCUT_GROUPS as readonly string[]).includes(m.group), m.id);
  }
  assert.equal(new Set(SHORTCUT_META.map((m) => m.id)).size, SHORTCUT_META.length);
});

test("the Gmail-standard actions are present and only the original set offers a rebind", () => {
  const ids = new Set(SHORTCUT_META.map((m) => m.id));
  for (const id of ["next", "prev", "archive", "trash", "spam", "snooze", "compose", "reply", "replyAll", "forward", "focusSearch", "back", "markRead", "markUnread", "help", "undo", "selectAll", "selectNone", "goInbox", "goAllMail"]) {
    assert.ok(ids.has(id), id);
  }
  const rebindable = SHORTCUT_META.filter((m) => m.rebindable).map((m) => m.id).sort();
  assert.deepEqual(rebindable, ["archive", "compose", "label", "next", "prev", "reply", "snooze", "spam", "star", "trash"]);
});

test("default chords dispatch and a rebind replaces the default", () => {
  const { registry, fired } = registryWith(["archive"]);
  assert.equal(press(registry, { key: "e" }), true);
  registry.setOverrides({ archive: "d" });
  assert.equal(press(registry, { key: "e" }), false);
  assert.equal(press(registry, { key: "d" }), true);
  assert.deepEqual(fired, ["archive", "archive"]);
});

test("g-leader and * sequences resolve, and a wrong second key is retried on its own", () => {
  const { registry, fired } = registryWith(["goInbox", "goSent", "selectAll", "selectNone", "compose"]);
  for (const key of ["g", "t"]) press(registry, { key });
  for (const second of ["a", "n"]) {
    press(registry, { key: "*", shiftKey: true });
    press(registry, { key: second });
  }
  for (const key of ["g", "c"]) press(registry, { key });
  assert.deepEqual(fired, ["goSent", "selectAll", "selectNone", "compose"]);
});

test("the help list holds every visible binding once, in its group; hidden ones still dispatch", () => {
  const { registry } = registryWith(SHORTCUT_META.map((m) => m.id));
  const groups = registry.groups();
  const listed = groups.flatMap((g) => g.items.map((i) => i.id));
  const visible = SHORTCUT_META.filter((m) => !m.hidden).map((m) => m.id);
  assert.equal(listed.length, visible.length);
  assert.deepEqual(new Set(listed), new Set(visible));
  const groupOf = new Map(SHORTCUT_META.map((m) => [m.id, m.group]));
  for (const g of groups) {
    assert.ok(g.items.length > 0);
    for (const item of g.items) assert.equal(groupOf.get(item.id), g.title);
  }
  assert.equal(registry.list().length, SHORTCUT_META.length);
});

test("Ctrl+1..6 switch the six workspace apps, in order, and are ignored while typing", () => {
  assert.deepEqual(Object.keys(APP_SWITCHER_VIEW_BY_ID), APPS);
  assert.deepEqual(Object.values(APP_SWITCHER_VIEW_BY_ID), ["inbox", "calendar", "drive", "contacts", "tasks", "meet"]);
  const { registry, fired } = registryWith(APPS, { allowInInput: false });
  APPS.forEach((id, i) => assert.equal(press(registry, { key: String(i + 1), ctrlKey: true }), true, id));
  assert.deepEqual(fired, APPS);
  const input = { tagName: "INPUT", closest: () => ({}) };
  assert.equal(press(registry, { key: "1", ctrlKey: true, target: input }), false);
  for (const id of APPS) {
    const m = SHORTCUT_META.find((x) => x.id === id);
    assert.ok(m && !m.rebindable && !m.hidden, id);
  }
});

test("text fields and the contenteditable compose body count as typing", () => {
  // A fake closest() over the selector the registry passes.
  const tags = new Set(["INPUT", "TEXTAREA", "SELECT"]);
  const target = (tagName: string, editable = false) =>
    ({ tagName, closest: (sel: string) => ((tags.has(tagName) && /input|textarea|select/.test(sel)) || (editable && sel.includes("contenteditable")) ? {} : null) }) as unknown as EventTarget;
  for (const tag of tags) assert.equal(isTypingTarget(target(tag)), true, tag);
  assert.equal(isTypingTarget(target("SPAN", true)), true);
  assert.equal(isTypingTarget(target("DIV")), false);
  assert.equal(isTypingTarget(null), false);
  assert.equal(isTypingTarget({ tagName: "SPAN" } as unknown as EventTarget), false);
});

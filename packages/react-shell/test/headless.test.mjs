// Hooks run inside a server render, so no DOM is needed; option refs are called by hand with stand-in elements.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { useSegmentedControl, useToggle } from "../dist/react/headless.js";

function capture(fn) {
  let out;
  renderToStaticMarkup(createElement(() => {
    out = fn();
    return null;
  }));
  return out;
}

const key = (name) => ({
  key: name,
  prevented: false,
  preventDefault() {
    this.prevented = true;
  },
});

test("toggle: click, Space and Enter flip the value; other keys do nothing", () => {
  const changes = [];
  const props = capture(() => useToggle({ checked: true, onChange: (v) => changes.push(v), label: "Wi-Fi" }));
  assert.deepEqual([props.role, props["aria-checked"], props["aria-label"], props["aria-disabled"], props.tabIndex], ["switch", true, "Wi-Fi", false, 0]);
  // Headless: no class, style or id to overwrite the host's.
  assert.deepEqual(Object.keys(props).sort(), ["aria-checked", "aria-disabled", "aria-label", "onClick", "onKeyDown", "role", "tabIndex"]);
  props.onClick({});
  for (const name of [" ", "Enter"]) {
    const event = key(name);
    props.onKeyDown(event);
    assert.equal(event.prevented, true);
  }
  const other = key("a");
  props.onKeyDown(other);
  assert.equal(other.prevented, false);
  assert.deepEqual(changes, [false, false, false]);
});

test("toggle disabled: out of the tab order and nothing changes", () => {
  const changes = [];
  const props = capture(() => useToggle({ checked: false, onChange: (v) => changes.push(v), label: "x", disabled: true }));
  assert.deepEqual([props["aria-disabled"], props.tabIndex], [true, -1]);
  props.onClick({});
  const enter = key("Enter");
  props.onKeyDown(enter);
  assert.equal(enter.prevented, false);
  assert.deepEqual(changes, []);
});

const options = [{ value: "a" }, { value: "b", disabled: true }, { value: "c" }, { value: "d" }];

function control(value, extra = {}) {
  const changes = [];
  const focused = [];
  const c = capture(() => useSegmentedControl({ value, options, onChange: (v) => changes.push(v), label: "Mode", mode: "radio", ...extra }));
  for (const o of options) c.getOptionProps(o.value).ref({ focus: () => focused.push(o.value) });
  return { c, changes, focused };
}

test("radio mode: radiogroup roles and one roving tab stop", () => {
  const { c } = control("c");
  assert.deepEqual(c.groupProps, { role: "radiogroup", "aria-label": "Mode", "aria-disabled": false });
  const on = c.getOptionProps("c");
  const off = c.getOptionProps("a");
  assert.deepEqual([on.role, on["aria-checked"], on.tabIndex], ["radio", true, 0]);
  assert.deepEqual([off.role, off["aria-checked"], off.tabIndex], ["radio", false, -1]);
  const unselected = control("zzz").c;
  assert.equal(unselected.getOptionProps("a").tabIndex, 0);
  assert.equal(unselected.getOptionProps("c").tabIndex, -1);
});

test("radio mode: arrows, Home and End select and focus enabled options, wrapping", () => {
  const press = (from, name) => {
    const { c, changes, focused } = control(from);
    const event = key(name);
    c.getOptionProps(from).onKeyDown(event);
    return [changes, focused, event.prevented];
  };
  assert.deepEqual(press("a", "ArrowRight"), [["c"], ["c"], true]);
  assert.deepEqual(press("c", "ArrowDown"), [["d"], ["d"], true]);
  assert.deepEqual(press("a", "ArrowLeft"), [["d"], ["d"], true]);
  assert.deepEqual(press("c", "ArrowUp"), [["a"], ["a"], true]);
  assert.deepEqual(press("c", "Home"), [["a"], ["a"], true]);
  assert.deepEqual(press("c", "End"), [["d"], ["d"], true]);
  assert.deepEqual(press("a", "x"), [[], [], false]);
});

test("radio mode: a disabled option or group refuses click and keys", () => {
  const one = control("a");
  one.c.getOptionProps("b").onClick({});
  one.c.getOptionProps("b").onKeyDown(key("ArrowLeft"));
  assert.deepEqual(one.changes, []);
  assert.equal(one.c.getOptionProps("b").tabIndex, -1);
  one.c.getOptionProps("c").onClick({});
  assert.deepEqual(one.changes, ["c"]);

  const all = control("a", { disabled: true });
  assert.equal(all.c.groupProps["aria-disabled"], true);
  all.c.getOptionProps("c").onClick({});
  assert.deepEqual(all.changes, []);
  assert.equal(all.c.getOptionProps("c").tabIndex, -1);
});

test("toggle mode: pressed buttons, every enabled one a tab stop, no arrow handling", () => {
  const { c, changes } = control("a", { mode: "toggle", label: undefined });
  assert.deepEqual(c.groupProps, { role: "group", "aria-label": undefined, "aria-disabled": false });
  assert.equal(c.getOptionProps("a")["aria-pressed"], true);
  const other = c.getOptionProps("c");
  assert.deepEqual([other["aria-pressed"], other.tabIndex, other.role, other.onKeyDown], [false, 0, undefined, undefined]);
  assert.equal(c.getOptionProps("b").tabIndex, -1);
  c.getOptionProps("b").onClick({});
  c.getOptionProps("d").onClick({});
  assert.deepEqual(changes, ["d"]);
});

// Markup and handler checks (server render and direct handler calls; real focus is not simulated).
import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { Table, TableBody, TableCaption, TableCell, TableHead, TableHeaderCell, TableMessage, TableRow } from "../dist/react/table.js";

const html = (node) => renderToStaticMarkup(node);
const inHead = (props) => html(h("table", null, h("thead", null, h("tr", null, h(TableHeaderCell, props, "Name")))));
const inBody = (props) => html(h("table", null, h("tbody", null, h(TableRow, props, h(TableCell, null, "a")))));

test("a native table with a name, scoped headers, row headers and numeric cells", () => {
  const out = html(
    h(Table, { label: "Log" },
      h(TableCaption, null, "Services"),
      h(TableHead, null, h(TableRow, null, h(TableHeaderCell, null, "Time"), h(TableHeaderCell, { align: "end" }, "Size"))),
      h(TableBody, null, h(TableRow, null, h(TableCell, { rowHeader: true }, "10:00"), h(TableCell, { numeric: true }, "12")))),
  );
  for (const part of [
    '<table aria-label="Log" class="rk-table">',
    '<caption class="rk-table__caption">Services</caption>',
    '<th scope="col" class="rk-table__th">Time</th>',
    '<th scope="col" class="rk-table__th rk-table__cell--end">Size</th>',
    '<th scope="row" class="rk-table__cell rk-table__rowhead">10:00</th>',
    '<td class="rk-table__cell rk-table__cell--numeric rk-table__cell--end">12</td>',
  ]) assert.ok(out.includes(part), part);
  assert.equal(/aria-busy|aria-sort/.test(out), false);
  assert.ok(html(h(Table, { pending: true }, h(TableBody))).includes('aria-busy="true"'));
});

test("aria-sort and the sort button follow sort and onSort", () => {
  const sorted = inHead({ sort: "ascending", onSort: () => undefined });
  assert.ok(sorted.includes('aria-sort="ascending"'));
  assert.ok(sorted.includes('<button type="button" class="rk-table__sort">'));
  assert.ok(inHead({ onSort: () => undefined }).includes('aria-sort="none"'));
  assert.equal(/<button|aria-sort/.test(inHead({})), false);
  const passive = inHead({ sort: "descending" });
  assert.ok(passive.includes('aria-sort="descending"'));
  assert.equal(passive.includes("<button"), false);
});

test("row states show in markup; only an enabled activatable row is a Tab stop", () => {
  assert.equal(inBody({}).includes("tabindex"), false);
  const active = inBody({ onActivate: () => undefined, selected: true });
  assert.ok(active.includes('tabindex="0"') && active.includes('aria-selected="true"'));
  const off = inBody({ onActivate: () => undefined, disabled: true });
  assert.equal(off.includes("tabindex"), false);
  assert.ok(off.includes('aria-disabled="true"'));
  assert.ok(inBody({ error: true }).includes('data-error="true"'));
});

const key = (name, target, currentTarget = target) => ({
  key: name,
  target,
  currentTarget,
  defaultPrevented: false,
  preventDefault() {
    this.defaultPrevented = true;
  },
});

test("Enter and Space activate; other keys and keys from inner controls do not", () => {
  let activated = 0;
  const row = TableRow({ onActivate: () => activated++, children: null });
  const self = {};
  const enter = key("Enter", self);
  row.props.onKeyDown(enter);
  assert.equal(enter.defaultPrevented, true);
  row.props.onKeyDown(key(" ", self));
  assert.equal(activated, 2);
  row.props.onKeyDown(key("a", self));
  row.props.onKeyDown(key("Enter", {}, self));
  assert.equal(activated, 2);
});

test("a click activates unless it lands on a control inside the row", () => {
  let activated = 0;
  const row = TableRow({ onActivate: () => activated++, children: null });
  row.props.onClick({ target: { closest: () => null } });
  row.props.onClick({ target: { closest: () => ({}) } });
  assert.equal(activated, 1);
});

test("a disabled row never activates, and a caller's onKeyDown can veto", () => {
  let activated = 0;
  const self = {};
  const disabled = TableRow({ onActivate: () => activated++, disabled: true, children: null });
  assert.equal(disabled.props.onClick, undefined);
  disabled.props.onKeyDown(key("Enter", self));
  const vetoed = TableRow({ onActivate: () => activated++, onKeyDown: (e) => e.preventDefault(), children: null });
  vetoed.props.onKeyDown(key("Enter", self));
  assert.equal(activated, 0);
});

test("the message row spans the columns; an error is an alert, the rest a status", () => {
  const message = (props) => html(h("table", null, h("tbody", null, h(TableMessage, props, "x"))));
  const empty = message({ colSpan: 4 });
  assert.ok(/colspan="4"/i.test(empty) && empty.includes('role="status"'));
  assert.ok(message({ colSpan: 2, tone: "error" }).includes('role="alert"'));
});

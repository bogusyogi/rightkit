// Server-rendered markup only: focus, keys and timing of these surfaces need a browser.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ActionDialog, ConfirmDialog, Dialog, ModalShell, PromptDialog } from "../dist/react/overlays.js";
import { CommandPalette, rankCommands } from "../dist/react/palette.js";
import { ToastViewport } from "../dist/react/toasts.js";
import { createToastBus } from "../dist/toast.js";

const noop = () => undefined;
const html = (node) => renderToStaticMarkup(node);
const commands = [
  { id: "a", label: "Open file", run: noop },
  { id: "b", label: "Save file", keywords: ["write"], run: noop },
];

test("dialogs are modal and named by their visible title or by ariaLabel", () => {
  const titled = html(h(Dialog, { title: "Rename", description: "Pick a name", onClose: noop }));
  assert.match(titled, /role="dialog" aria-modal="true" aria-labelledby="[^"]+" aria-describedby="[^"]+"/);
  const named = html(h(Dialog, { title: "T", ariaLabel: "Named", onClose: noop }));
  assert.ok(named.includes('aria-label="Named"') && named.includes("<h2"));
  assert.equal(named.includes("aria-labelledby"), false);
  const shell = html(h(ModalShell, { label: "x", labelledBy: "head", ariaLabel: "Named", onClose: noop }, "b"));
  assert.ok(shell.includes('aria-label="Named"'));
  assert.equal(shell.includes("aria-labelledby"), false);
});

test("slot and extra classes are added to the rk classes, not in place of them", () => {
  const out = html(
    h(Dialog, { title: "Rename", slots: { root: "d-root", header: "d-head", body: "d-body", footer: "d-foot", overlay: "d-over" }, actions: h("button", null, "OK"), onClose: noop }, h("p", null, "x")),
  );
  for (const part of ["d-root", "rk-modal__title d-head", "rk-modal__body d-body", "rk-modal__actions d-foot", "rk-overlay--center d-over"]) {
    assert.ok(out.includes(part), part);
  }
  assert.equal(html(h(Dialog, { title: "Plain", onClose: noop }, h("p", null, "x"))).includes("rk-modal__body"), false);
  const styled = html(h(ModalShell, { label: "x", onClose: noop, overlayClassName: "o1", overlayStyle: { background: "red" } }, "b"));
  assert.ok(styled.includes('class="rk-overlay rk-overlay--center o1" style="background:red"'));
});

test("ActionDialog renders its actions in order with variant, class and disabled", () => {
  const out = html(
    h(ActionDialog, {
      title: "Save?",
      role: "alertdialog",
      onClose: noop,
      actions: [
        { id: "1", label: "Discard", variant: "danger", onClick: noop },
        { id: "2", label: "Cancel", onClick: noop, className: "mid" },
        { id: "3", label: "Save", variant: "primary", onClick: noop, disabled: true },
      ],
    }),
  );
  assert.ok(out.includes('role="alertdialog"'));
  const buttons = [...out.matchAll(/<button type="button" class="([^"]*)"[^>]*>([^<]*)<\/button>/g)].map((m) => [m[1], m[2]]);
  assert.deepEqual(buttons, [
    ["rk-btn rk-btn--danger", "Discard"],
    ["rk-btn rk-btn--secondary mid", "Cancel"],
    ["rk-btn rk-btn--primary", "Save"],
  ]);
  assert.ok(out.includes("disabled"));
});

test("a destructive ConfirmDialog is an alertdialog; a role override wins", () => {
  const confirm = (props) => html(h(ConfirmDialog, { title: "Delete?", onConfirm: noop, onCancel: noop, ...props }));
  assert.ok(confirm({}).includes('role="dialog"'));
  assert.ok(confirm({ danger: true }).includes('role="alertdialog"'));
  assert.ok(confirm({ danger: true, role: "dialog" }).includes('role="dialog"'));
});

test("a secret prompt is a password field with no autofill; a plain one is not", () => {
  const prompt = (props) => html(h(PromptDialog, { title: "PIN", label: "PIN", onSubmit: noop, onCancel: noop, ...props }));
  const secret = prompt({ secret: true });
  assert.ok(secret.includes('type="password"'));
  assert.match(secret, /autocomplete="off"/i);
  assert.equal(prompt({}).includes('type="password"'), false);
});

test("palette: separate input label, custom rank, custom icons, width", () => {
  const split = html(h(CommandPalette, { commands, onClose: noop, labels: { inputAriaLabel: "Search files", placeholder: "Type" } }));
  assert.ok(split.includes('aria-label="Search files"') && split.includes('placeholder="Type"'));
  assert.ok(split.includes("width:640px"));
  assert.ok(html(h(CommandPalette, { commands, onClose: noop, paletteWidth: 520 })).includes("width:520px"));
  const ranked = html(h(CommandPalette, { commands, onClose: noop, rank: (list) => list.filter((c) => c.id === "b") }));
  assert.ok(ranked.includes("Save file"));
  assert.equal(ranked.includes("Open file"), false);
  const icons = html(h(CommandPalette, { commands: [{ id: "a", label: "A", icon: h("i", null, "old"), run: noop }], onClose: noop, searchIcon: h("em", null, "S"), renderIcon: (c) => h("u", null, c.id) }));
  assert.ok(icons.includes("<em>S</em>") && icons.includes("<u>a</u>"));
  assert.equal(icons.includes("<i>old</i>"), false);
});

test("built-in ranking matches keywords and honours the limit", () => {
  assert.deepEqual(rankCommands(commands, "write").map((c) => c.id), ["b"]);
  assert.deepEqual(rankCommands(commands, "").map((c) => c.id), ["a", "b"]);
  assert.equal(rankCommands(commands, "", 1).length, 1);
});

test("the toast stack is a polite live region with placement only when asked", () => {
  const plain = html(h(ToastViewport, { bus: createToastBus() }));
  assert.ok(plain.includes('aria-live="polite"'));
  assert.equal(plain.includes("data-placement"), false);
  assert.ok(html(h(ToastViewport, { bus: createToastBus(), placement: "top-center" })).includes('data-placement="top-center"'));
});

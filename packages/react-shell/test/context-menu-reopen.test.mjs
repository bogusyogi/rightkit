import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { useContextMenu } from "../dist/react/contextmenu.js";

// A state change made while rendering renders again, so each pass below is one step, with no page needed.
test("reopen opens again where the menu last opened, with the new context, after the current one closed", () => {
  const later = [];
  const seen = [];
  const items = (context) => [{ id: context, label: context }];
  const note = ({ element, isOpen }) =>
    seen.push(isOpen ? { key: element.key, x: element.props.x, y: element.props.y, ids: element.props.items.map((item) => item.id) } : null);
  let pass = 0;
  function Host() {
    const menu = useContextMenu(items, "Row actions");
    pass += 1;
    if (pass === 1) {
      menu.open({ clientX: 12, clientY: 34, preventDefault() {}, stopPropagation() {} }, "first");
    } else if (pass === 2) {
      note(menu);
      menu.close();
      menu.reopen("again");
    } else if (pass === 3) {
      note(menu);
      for (const run of later.splice(0)) run();
    } else if (pass === 4) {
      note(menu);
    }
    return null;
  }
  globalThis.window = { setTimeout: (run) => later.push(run) };
  try {
    renderToStaticMarkup(createElement(Host));
  } finally {
    delete globalThis.window;
  }
  assert.deepEqual(seen, [
    { key: "1", x: 12, y: 34, ids: ["first"] },
    null,
    { key: "2", x: 12, y: 34, ids: ["again"] },
  ]);
});

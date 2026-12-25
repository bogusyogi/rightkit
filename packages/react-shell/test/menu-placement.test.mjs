import { test } from "node:test";
import assert from "node:assert/strict";
import { anchorPoint } from "../dist/react/contextmenu.js";
import { floatingPanelStyle } from "../dist/geometry.js";

// What ContextMenu does with `anchor`: the anchor point, then the clamp into the viewport.
const place = (rect, width, height, viewport) => {
  const { x, y } = anchorPoint(rect, "bottom-end", { width, height }, viewport);
  const style = floatingPanelStyle({ x, y, width, estimatedHeight: height, viewportWidth: viewport.width, viewportHeight: viewport.height });
  return { left: style.left, top: style.top };
};

test("a bottom-end menu from a top toolbar hangs under the trigger, right edges aligned, 4px below and 8px inside the window", () => {
  const width = 220;
  for (const viewport of [{ width: 800, height: 500 }, { width: 1440, height: 900 }]) {
    for (const right of [30, 227, 228, 236, 600, viewport.width - 8, viewport.width]) {
      for (const height of [40, 96, 152]) {
        const rect = { left: right - 30, top: 8, right, bottom: 40 };
        assert.deepEqual(place(rect, width, height, viewport), { left: Math.max(8, Math.min(right - width, viewport.width - 8 - width)), top: 44 }, `${viewport.width} ${right} ${height}`);
      }
    }
  }
});

test("a menu with no room below opens above its trigger instead of covering it", () => {
  const rect = { left: 500, top: 450, right: 530, bottom: 480 };
  assert.deepEqual(place(rect, 220, 152, { width: 800, height: 500 }), { left: 310, top: 294 });
});

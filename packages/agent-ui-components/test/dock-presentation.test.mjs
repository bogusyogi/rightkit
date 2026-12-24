import { test } from "node:test";
import assert from "node:assert/strict";
import { dockPresentation, headerToolsShown, maximizeToggled } from "@rightkit/agent-ui-components/lib/shellLayout";

test("an open right panel takes the rail's place and marks its tool", () => {
  assert.deepEqual(dockPresentation({ showRightPanel: true, rightTab: "files", railOpen: true }), {
    activeToolPanel: "files",
    agentsPanelOpen: false,
    railShown: false,
  });
  assert.deepEqual(dockPresentation({ showRightPanel: true, rightTab: "background-tasks", railOpen: false }), {
    activeToolPanel: null,
    agentsPanelOpen: true,
    railShown: false,
  });
  assert.deepEqual(dockPresentation({ showRightPanel: false, rightTab: "files", railOpen: true }), {
    activeToolPanel: null,
    agentsPanelOpen: false,
    railShown: true,
  });
});

test("header tools hide during setup and under a maximized pane", () => {
  assert.equal(headerToolsShown(false, null), true);
  assert.equal(headerToolsShown(true, null), false);
  assert.equal(headerToolsShown(false, "right"), false);
});

test("maximizing the maximized pane restores it", () => {
  assert.equal(maximizeToggled("right", "right"), null);
  assert.equal(maximizeToggled("terminal", "right"), "right");
  assert.equal(maximizeToggled(null, "terminal"), "terminal");
});

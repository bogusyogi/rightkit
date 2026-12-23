import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  SCHEDULE_DELIVERY_KINDS,
  scheduleHasMaxRuntime,
  scheduleIsDelivered,
  toScheduleMode,
} from "@rightkit/agent-ui-core/hooks/runtime/useSchedulesRuntime";
import { atLeastOne, atLeastZero } from "@rightkit/agent-ui-core/lib/utils";
import { usePaletteStore, usePaletteView } from "@rightkit/agent-ui-core/state/paletteStore";

function paletteView() {
  let view;
  renderToStaticMarkup(createElement(function Probe() {
    view = usePaletteView();
    return null;
  }));
  return view;
}

test("the palette's active row is the same item in store order and in grouped order", () => {
  const item = (key, group) => ({ key, group, label: key });
  usePaletteStore.setState({ items: [item("view", "Views"), item("session", "Sessions")], active: 0, query: "" });
  const view = paletteView();
  assert.deepEqual(view.visibleItems.map((row) => row.key), ["session", "view"]);
  assert.equal(view.activeIndex, 1);
  view.setActiveIndex(0);
  assert.equal(usePaletteStore.getState().active, 1);
  assert.equal(paletteView().activeIndex, 0);
  view.setActiveIndex(9);
  assert.equal(usePaletteStore.getState().active, 1);
  usePaletteStore.setState({ active: 7 });
  assert.equal(paletteView().activeIndex, 0);
});

test("delivery and runtime fields apply only to the drafts that use them", () => {
  assert.ok(SCHEDULE_DELIVERY_KINDS.every((deliveryKind) => scheduleIsDelivered({ deliveryKind })));
  assert.equal(scheduleIsDelivered({ deliveryKind: "none" }), false);
  assert.equal(scheduleHasMaxRuntime({ mode: "scriptOnly" }), true);
  assert.equal(scheduleHasMaxRuntime({ mode: "agent" }), false);
  assert.deepEqual(["scriptOnly", "agent", "other", undefined].map(toScheduleMode), ["scriptOnly", "agent", "agent", "agent"]);
});

test("typed amounts are held to their minimum", () => {
  assert.deepEqual(["3", "-2", "", "x"].map(atLeastZero), [3, 0, 0, 0]);
  assert.deepEqual(["3", "-2", "", "x"].map(atLeastOne), [3, 1, 1, 1]);
});

import { test } from "node:test";
import assert from "node:assert/strict";
import {
  formatScheduleAdminAuditDetails,
  formatScheduleRunContext,
  recipeParameterInput,
} from "../dist/components/runtime/runtimeUtils.js";
import { RECIPE_SCHEDULE_DELIVERY_KINDS, recentScheduleAudit } from "../dist/components/runtime/scheduleDraft.js";

test("a recipe parameter gets the input its type needs", () => {
  assert.deepEqual(["boolean", "number", "secret", "string"].map(recipeParameterInput), ["boolean", "number", "password", "text"]);
});

test("a recipe can be scheduled with a desktop notification", () => {
  assert.ok(RECIPE_SCHEDULE_DELIVERY_KINDS.includes("desktop_notification"));
});

test("a schedule run names every part of its persisted context", () => {
  const text = formatScheduleRunContext({
    mode: "plan",
    toolset: "review",
    executionBackend: "docker",
    workdir: "sub/dir",
    skills: ["audit", "notes"],
    deliveryKinds: ["webhook"],
    sourceRecipeId: "nightly",
  });
  for (const part of ["plan", "toolset review", "backend docker", "workdir sub/dir", "skills audit, notes", "delivery webhook", "recipe nightly"]) {
    assert.ok(text.includes(part), `missing ${part} in ${text}`);
  }
  assert.equal(formatScheduleRunContext(null), "No run context");
});

test("the schedule admin audit shows its first six events, and an event without details says so", () => {
  assert.deepEqual(recentScheduleAudit([1, 2, 3, 4, 5, 6, 7, 8]), [1, 2, 3, 4, 5, 6]);
  assert.equal(formatScheduleAdminAuditDetails({}), "no details");
});

import { test } from "node:test";
import assert from "node:assert/strict";
import { routeTargetFromToken, sessionContextDrift } from "@rightkit/agent-ui-hooks";

const path = (id) => `/session/${encodeURIComponent(id)}`;
const token = (pathname, search = "", hash = "") => `${pathname}:${search}:${hash}`;
const args = (overrides = {}) => ({
  startRouteToken: token(path("sess-a")),
  nowRouteToken: token(path("sess-a")),
  startSelectedStoredId: "sess-a",
  nowSelectedStoredId: "sess-a",
  submitTargetStoredId: "sess-a",
  ...overrides,
});

test("a route token maps session, settings and new-chat paths", () => {
  assert.equal(routeTargetFromToken(token(path("sess-a"))), "sess-a");
  assert.equal(routeTargetFromToken(token("/settings")), null);
  assert.equal(routeTargetFromToken(token("/new-chat")), "__new__");
});

test("search and hash do not select a different chat", () => {
  assert.equal(routeTargetFromToken(token(path("sess-a"), "?pane=runtime", "#reply")), "sess-a");
});

test("a bare pathname is accepted and session ids are decoded", () => {
  assert.equal(routeTargetFromToken(path("session:a")), "session:a");
  assert.equal(routeTargetFromToken("/sessions/sess-b"), "sess-b");
});

test("a malformed encoded session URL targets no chat", () => {
  assert.equal(routeTargetFromToken("/session/%E0%A4%A"), null);
});

test("search and hash churn on the route is not drift", () => {
  assert.equal(sessionContextDrift(args({ nowRouteToken: token(path("sess-a"), "?pane=runtime", "#reply") })), null);
});

test("a selection reset to null during reconnect is not drift", () => {
  assert.equal(sessionContextDrift(args({ nowSelectedStoredId: null })), null);
});

test("selecting another stored session is drift", () => {
  assert.equal(sessionContextDrift(args({ nowSelectedStoredId: "sess-b" })), "selection:sess-a->sess-b");
});

test("a changed routed session is drift", () => {
  assert.equal(sessionContextDrift(args({ nowRouteToken: token(path("sess-b")) })), "route:sess-a->sess-b");
});

test("moving from an existing chat to a new chat mid-submit is drift", () => {
  assert.equal(sessionContextDrift(args({ nowRouteToken: token("/new-chat") })), "route:sess-a->__new__");
});

test("a route that is not a chat is not drift", () => {
  assert.equal(sessionContextDrift(args({ nowRouteToken: token("/settings") })), null);
});

test("the route and the selection may move onto the submit target", () => {
  assert.equal(
    sessionContextDrift(args({ startRouteToken: token("/new-chat"), startSelectedStoredId: null, nowSelectedStoredId: null })),
    null,
  );
  assert.equal(sessionContextDrift(args({ startSelectedStoredId: null })), null);
});

test("a new-chat draft with no target that switches to an existing chat drifts", () => {
  assert.equal(
    sessionContextDrift(args({
      startRouteToken: token("/new-chat"),
      nowRouteToken: token(path("sess-b")),
      startSelectedStoredId: null,
      nowSelectedStoredId: "sess-b",
      submitTargetStoredId: null,
    })),
    "route:__new__->sess-b",
  );
});

test("a submit that did not come from the composer is not checked against it", () => {
  assert.equal(sessionContextDrift(args({ submitTargetComposerScope: "sess-a" })), null);
});

test("a composer scope that matches the submit target is not drift", () => {
  assert.equal(sessionContextDrift(args({ composerScope: "sess-a", submitTargetComposerScope: "sess-a" })), null);
});

test("composer drift is reported before route or selection drift", () => {
  assert.equal(
    sessionContextDrift(args({
      nowRouteToken: token(path("sess-b")),
      nowSelectedStoredId: "sess-b",
      composerScope: "sess-b",
      submitTargetComposerScope: "sess-a",
    })),
    "composer:sess-b->sess-a",
  );
});

test("a compressed live tip that keeps its lineage root is not drift", () => {
  assert.equal(
    sessionContextDrift(args({
      startRouteToken: token(path("tip")),
      nowRouteToken: token(path("tip")),
      startSelectedStoredId: "tip",
      nowSelectedStoredId: "tip",
      submitTargetStoredId: "tip",
      composerScope: "root",
      submitTargetComposerScope: "root",
    })),
    null,
  );
});

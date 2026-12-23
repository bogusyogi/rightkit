import { test } from "node:test";
import assert from "node:assert/strict";
import { createConnectionAttemptState } from "../dist/lib/connection/connectionAttemptState.js";
import {
  isAuthRejectionError,
  isGatedMissingHealthError,
  isMissingHealthEndpointError,
  isStaleConnectionError,
  projectConnectionError,
} from "../dist/lib/connection/connectionErrorProjection.js";
import { getRecoveryConfig, resolveRecoveryNextStep } from "../dist/lib/connection/recovery/recoveryPolicy.js";

const httpError = (status, message) => Object.assign(new Error(message), { status });

test("an invalidated attempt cannot publish a late descriptor", async () => {
  const state = createConnectionAttemptState();
  let resolveOld;
  const probe = new Promise((resolve) => (resolveOld = resolve));
  const oldAttempt = state.startAttempt();
  const oldResult = probe.then((descriptor) => {
    if (!state.isCurrentAttempt(oldAttempt)) throw new Error("superseded by a newer connection attempt");
    return descriptor;
  });
  assert.equal(state.setPromise(oldAttempt, oldResult), true);
  state.invalidate();
  const newResult = Promise.resolve("http://new.example");
  assert.equal(state.setPromise(state.startAttempt(), newResult), true);
  resolveOld("http://old.example");
  await assert.rejects(oldResult, /superseded/);
  assert.equal(state.getPromise(), newResult);
});

test("a stale process exit or rejection cannot clear a newer connection attempt", () => {
  const state = createConnectionAttemptState();
  const oldAttempt = state.startAttempt();
  assert.equal(state.setPromise(oldAttempt, Promise.resolve("old")), true);
  const oldOwner = state.attachProcess(oldAttempt, { id: "old" });
  assert.ok(oldOwner);
  state.invalidate();
  const newAttempt = state.startAttempt();
  const newPromise = Promise.resolve("new");
  const newProcess = { id: "new" };
  assert.equal(state.setPromise(newAttempt, newPromise), true);
  assert.ok(state.attachProcess(newAttempt, newProcess));
  assert.equal(state.clearForCurrentProcess(oldOwner), false);
  assert.equal(state.clearPromiseForAttempt(oldAttempt), false);
  assert.equal(state.getProcess(), newProcess);
  assert.equal(state.getPromise(), newPromise);
});

test("the current process exit clears its process and connection promise", () => {
  const state = createConnectionAttemptState();
  const attempt = state.startAttempt();
  assert.equal(state.setPromise(attempt, Promise.resolve("current")), true);
  const owner = state.attachProcess(attempt, { id: "current" });
  assert.equal(state.clearForCurrentProcess(owner), true);
  assert.equal(state.clearPromiseForAttempt(attempt), true);
  assert.equal(state.getProcess(), null);
  assert.equal(state.getPromise(), null);
});

test("an invalidated attempt cannot attach a late-spawned process", () => {
  const state = createConnectionAttemptState();
  const stale = state.startAttempt();
  state.invalidate();
  assert.equal(state.attachProcess(stale, { id: "late" }), null);
  assert.equal(state.getProcess(), null);
});

test("connection failures project into the matching recovery", () => {
  const local = projectConnectionError(new Error("ECONNREFUSED"), "local");
  assert.equal(local.kind, "unreachable");
  assert.equal(local.recoveryVariant, "local-unavailable");
  assert.equal(local.retryable, true);
  assert.equal(projectConnectionError(httpError(404, "Not Found"), "remote").kind, "missing");
  assert.equal(projectConnectionError(httpError(404, "wrong service"), "remote").kind, "wrong-service");
  assert.equal(projectConnectionError(new Error("wrong service at host"), "remote").kind, "wrong-service");
  const incompatible = projectConnectionError(httpError(426, "update required"), "remote");
  assert.equal(incompatible.kind, "incompatible");
  assert.equal(incompatible.recoveryVariant, "remote-incompatible");
});

test("auth failures are actionable without exposing credentials", () => {
  const projection = projectConnectionError(
    httpError(401, "https://user:secret@example.com/api?token=top-secret"),
    "remote",
  );
  assert.equal(projection.kind, "unauthorized");
  assert.equal(projection.retryable, false);
  assert.equal(projection.detail.includes("top-secret"), false);
  assert.equal(projection.detail.includes("secret"), false);
});

test("superseded attempts are non-recovering stale results", () => {
  const error = Object.assign(new Error("Bootstrap was superseded by newer settings."), { kind: "superseded" });
  const projection = projectConnectionError(error, "remote");
  assert.equal(projection.stale, true);
  assert.equal(projection.recoveryVariant, null);
  assert.equal(projection.retryable, false);
  assert.equal(isStaleConnectionError(error), true);
});

test("health error predicates keep missing-route and gate distinctions", () => {
  assert.equal(isMissingHealthEndpointError(httpError(404, "Not Found")), true);
  assert.equal(isMissingHealthEndpointError(httpError(500, "boom")), false);
  assert.equal(isAuthRejectionError(httpError(403, "Forbidden")), true);
  assert.equal(isGatedMissingHealthError(httpError(401, '{"reason":"no_cookie"}')), true);
  assert.equal(isGatedMissingHealthError(httpError(401, "Unauthorized")), false);
});

test("recovery actions route to the next step", () => {
  const variants = [
    "local-unavailable",
    "remote-unreachable",
    "remote-incompatible",
    "remote-wrong-service",
    "remote-missing",
    "missing-default-host",
  ];
  for (const variant of variants) {
    const useLocal = variant === "local-unavailable" ? "local-setup" : "switch-default-to-local";
    assert.deepEqual(resolveRecoveryNextStep(variant, "use-local"), { kind: useLocal }, variant);
    assert.deepEqual(resolveRecoveryNextStep(variant, "use-remote"), { kind: "remote-form" }, variant);
  }
});

test("recovery screens offer retry and both actions where they apply", () => {
  for (const [variant, showRetry] of [["local-unavailable", true], ["remote-unreachable", true], ["remote-wrong-service", false]]) {
    const config = getRecoveryConfig(variant, "Host", "https://example.com");
    assert.equal(config.showRetry, showRetry, variant);
    assert.equal(config.showUseLocal, true, variant);
    assert.equal(config.showUseRemote, true, variant);
  }
});

test("remote descriptions redact credentials; local ones ignore the host", () => {
  const { description } = getRecoveryConfig(
    "remote-unreachable",
    "https://admin:s3cret@example.com:4096?token=super-secret&auth=abc123",
  );
  assert.equal(description.includes("s3cret"), false);
  assert.equal(description.includes("super-secret"), false);
  assert.equal(description.includes("REDACTED"), true);
  assert.equal(description.includes("example.com"), true);
  const host = "https://example.com?token=secret";
  for (const variant of ["local-unavailable", "missing-default-host"]) {
    assert.equal(getRecoveryConfig(variant, "Some Host", host).description.includes("example.com"), false);
  }
});

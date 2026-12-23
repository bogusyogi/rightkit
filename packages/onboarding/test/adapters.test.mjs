import { test } from "node:test";
import assert from "node:assert/strict";
import { licenseBackendFromView, licenseStateFromView, signInBackendFromOAuth } from "../dist/adapters.js";

const messages = {
  none: "",
  trialRequested: "Check your email to start the trial.",
  trialRefused: "A trial could not be started for this email.",
};
const messageText = (code) => messages[code] ?? "";
const view = (extra = {}) => ({ status: "none", lifecycle: "unlicensed", tier: null, validUntil: null, message: "none", ...extra });

test("every licence lifecycle maps to a step status, and the lifecycle wins over the coarse status", () => {
  const statusOf = (lifecycle, status = "active") => licenseStateFromView(view({ lifecycle, status })).status;
  assert.equal(statusOf("unlicensed", "none"), "none");
  assert.equal(statusOf("trial"), "trial");
  assert.equal(statusOf("expired_trial", "expired"), "expired");
  for (const lifecycle of ["active", "grace", "lifetime", "lifetime_provisional", "verification_required"]) {
    assert.equal(statusOf(lifecycle), "active", lifecycle);
  }
  assert.equal(statusOf("expired", "expired"), "expired");
  for (const lifecycle of ["migration_required", "clock_repair_required", "revoked", "invalid"]) {
    assert.equal(statusOf(lifecycle, "invalid"), "invalid", lifecycle);
  }
});

test("without a lifecycle the coarse status decides, and anything unknown is invalid, never active", () => {
  assert.equal(licenseStateFromView({ status: "grace" }).status, "active");
  assert.equal(licenseStateFromView({ status: "revoked" }).status, "invalid");
  assert.equal(licenseStateFromView({ status: "unverifiable" }).status, "invalid");
  assert.equal(licenseStateFromView({ status: "surprise", lifecycle: "surprise" }).status, "invalid");
});

test("the state carries tier, ISO validity, mapped detail and overridable labels, and no detail for the none message", () => {
  const state = licenseStateFromView(
    view({ status: "active", lifecycle: "active", tier: "pro", validUntil: Date.UTC(2027, 0, 2, 3, 4, 5), message: "trialRequested" }),
    { messageText, labels: { active: "Pro licence" } },
  );
  assert.deepEqual(state, {
    status: "active",
    label: "Pro licence",
    detail: "Check your email to start the trial.",
    tier: "pro",
    validUntil: "2027-01-02T03:04:05.000Z",
  });
  assert.deepEqual(licenseStateFromView(view(), { messageText }), { status: "none", label: "No licence", validUntil: null });
  assert.equal(licenseStateFromView(view({ validUntil: Number.NaN })).validUntil, null);
});

test("load and activate go through the native client and return the mapped states", async () => {
  const activated = [];
  const client = {
    status: async () => view(),
    activate: async (key) => {
      activated.push(key);
      return view({ status: "active", lifecycle: "active", tier: "plus" });
    },
  };
  const backend = licenseBackendFromView(client, { messageText });
  assert.equal((await backend.load()).status, "none");
  const state = await backend.activate("KEY-1");
  assert.deepEqual(activated, ["KEY-1"]);
  assert.equal(state.status, "active");
  assert.equal(state.tier, "plus");
});

test("a native failure reaches the step unchanged", async () => {
  const failure = new Error("That licence key was not accepted.");
  const backend = licenseBackendFromView({
    status: async () => view(),
    activate: async () => { throw failure; },
  });
  await assert.rejects(backend.activate("bad"), (error) => error === failure);
});

test("a trial is offered only when the client can request one and the app supplies the email", async () => {
  const trialEmails = [];
  const client = {
    status: async () => view(),
    activate: async () => view(),
    requestTrial: async (email) => {
      trialEmails.push(email);
      return { accepted: true, message: "trialRequested" };
    },
  };
  assert.equal(licenseBackendFromView(client).startTrial, undefined);
  assert.equal(licenseBackendFromView({ status: client.status, activate: client.activate }, { trialEmail: () => "a@example.com" }).startTrial, undefined);

  const backend = licenseBackendFromView(client, { messageText, trialEmail: async () => "  a@example.com " });
  const state = await backend.startTrial();
  assert.deepEqual(trialEmails, ["a@example.com"]);
  assert.equal(state.status, "none");
  assert.equal(state.detail, "Check your email to start the trial.");
});

test("a refused trial fails with the native message, and no email means requestTrial is never called", async () => {
  let requests = 0;
  const refusing = licenseBackendFromView(
    {
      status: async () => view(),
      activate: async () => view(),
      requestTrial: async () => { requests += 1; return { accepted: false, message: "trialRefused" }; },
    },
    { messageText, trialEmail: () => "a@example.com" },
  );
  await assert.rejects(refusing.startTrial(), { message: "A trial could not be started for this email." });

  const noEmail = licenseBackendFromView(
    {
      status: async () => view(),
      activate: async () => view(),
      requestTrial: async () => { requests += 1; return { accepted: true, message: "trialRequested" }; },
    },
    { trialEmail: () => " " },
  );
  await assert.rejects(noEmail.startTrial(), /email address/);
  assert.equal(requests, 1);
});

test("sign-in reads only signedIn and the account, and drops every other field", async () => {
  const providers = [{ id: "google" }, { id: "apple" }];
  const port = {
    status: async () => ({ signedIn: true, account: " a@example.com ", accessToken: "made-up-token" }),
    signIn: async () => undefined,
  };
  const backend = signInBackendFromOAuth(port, providers);
  assert.equal(backend.providers, providers);
  assert.deepEqual(await backend.load(), { signedIn: true, account: "a@example.com" });

  const notAnObject = signInBackendFromOAuth({ status: async () => "garbage", signIn: async () => undefined }, providers);
  assert.deepEqual(await notAnObject.load(), { signedIn: false });
  const truthyString = signInBackendFromOAuth({ status: async () => ({ signedIn: "yes" }), signIn: async () => undefined }, providers);
  assert.deepEqual(await truthyString.load(), { signedIn: false });
});

test("sign-in starts the chosen provider, and a sign-in that did not finish rejects", async () => {
  const providersCalled = [];
  let answer = { signedIn: true, account: "a@example.com", refreshToken: "made-up-refresh" };
  const signIn = async (provider) => {
    providersCalled.push(provider);
    if (answer instanceof Error) throw answer;
    return answer;
  };
  const backend = signInBackendFromOAuth({ status: async () => ({ signedIn: false }), signIn }, [{ id: "apple" }, { id: "google" }]);

  assert.deepEqual(await backend.start("apple"), { signedIn: true, account: "a@example.com" });
  assert.deepEqual(providersCalled, ["apple"]);

  answer = { signedIn: false };
  await assert.rejects(backend.start("google"), /did not finish/);

  answer = new Error("The browser was closed.");
  await assert.rejects(backend.start("google"), { message: "The browser was closed." });
});

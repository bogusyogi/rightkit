import { test, after } from "node:test";
import assert from "node:assert/strict";
import {
  ACCOUNT_HOME_MISMATCH,
  AccountsRequestError,
  accountForRateLimit,
  accountHomeConflict,
  addApiKeyAccount,
  buildHandoffSummary,
  describeAuthMethod,
  fetchAccountSelection,
  fetchSessionAuthMethod,
  groupPickerAccounts,
  parseAccountList,
  parseRateLimitEvent,
  parseSessionAuthMethod,
  putSessionAccount,
  removeApiKeyAccount,
} from "../dist/lib/accounts/accounts.js";

const realFetch = globalThis.fetch;
after(() => {
  globalThis.fetch = realFetch;
});
function serve(body = {}, status = 200) {
  const calls = [];
  globalThis.fetch = async (url, init) => (calls.push([String(url), init]), new Response(JSON.stringify(body), { status }));
  return calls;
}

const config = { url: "http://127.0.0.1:1/", token: "t" };
const models = [{ id: "model-a", label: "A" }];
const account = (kind, provider, slug, extra = {}) => ({
  id: `${kind}/${provider}/${slug}`,
  kind,
  provider,
  label: slug,
  ready: true,
  ...extra,
});

test("accounts group by provider with label, kind and email kept apart", () => {
  const accounts = parseAccountList({
    accounts: [
      account("api_key", "claude", "team", { label: "Team", email: "API key team" }),
      account("subscription", "claude", "work", { label: "Work", email: "w@example.com" }),
      account("subscription", "codex", "main"),
      account("api_key", "codex", "ci", { organization: "Org" }),
      { id: "mystery/claude/x", kind: "other", provider: "claude", label: "X" },
      { bad: true },
    ],
  });
  assert.deepEqual(accounts.map((a) => [a.label, a.kind, a.email]), [
    ["Team", "api_key", null],
    ["Work", "subscription", "w@example.com"],
    ["main", "subscription", null],
    ["ci", "api_key", null],
  ]);
  assert.equal(accounts[3].organization, "Org");
  const groups = groupPickerAccounts(accounts, models);
  assert.deepEqual(groups.map((g) => g.providerLabel), ["Claude", "Codex"]);
  assert.deepEqual(groups[0].accounts.map((a) => a.heading), ["Team (API key)", "Work · w@example.com (Subscription)"]);
  assert.deepEqual(groups[1].accounts.map((a) => a.heading), ["main (Subscription)", "ci (API key)"]);
  assert.deepEqual(groups[0].accounts[0].models, models);
});

test("the engine fingerprint keeps two organizations under one email distinct", () => {
  const [a, b, c] = parseAccountList([
    account("subscription", "claude", "a", { email: "x@example.com", fingerprint: "aaaa1111" }),
    account("subscription", "claude", "b", { email: "x@example.com", fingerprint: "bbbb2222" }),
    account("api_key", "claude", "k"),
  ]);
  assert.notEqual(a.fingerprint, b.fingerprint);
  assert.equal(c.fingerprint, null);
});

const raw = {
  $kind: "accountRateLimited",
  sessionId: "s1",
  provider: "claude",
  account: "w@example.com",
  accountId: "subscription/claude/work",
  accountKind: "subscription",
  email: "w@example.com",
  organization: "Acme",
  status: "rejected",
  rateLimitType: "five_hour",
  resetsAt: 1_800_000_000,
  utilization: 1,
};

test("a rate-limit event is normalized with resetsAt in milliseconds", () => {
  const { $kind, ...expected } = raw;
  assert.deepEqual(parseRateLimitEvent(raw), { ...expected, resetsAt: 1_800_000_000_000 });
  assert.equal(parseRateLimitEvent({ ...raw, status: "allowed_warning" }).status, "warning");
  assert.equal(parseRateLimitEvent({}), null);
  assert.equal(parseRateLimitEvent({ account: "Team", accountKind: "api_key", email: "Team" }).email, null);
});

test("a rate-limit event matches by account id before any label", () => {
  const accounts = parseAccountList([
    account("api_key", "claude", "team"),
    account("subscription", "claude", "team"),
    account("subscription", "claude", "work", { label: "Work", email: "w@example.com" }),
    account("subscription", "claude", "spare"),
  ]);
  const event = parseRateLimitEvent(raw);
  assert.equal(accountForRateLimit(accounts, { ...event, account: "team", accountId: "subscription/claude/team" }).kind, "subscription");
  assert.equal(accountForRateLimit(accounts, event).id, "subscription/claude/work");
  assert.equal(accountForRateLimit(accounts, { ...event, accountId: null, account: "spare" }).id, "subscription/claude/spare");
  assert.equal(accountForRateLimit(accounts, { ...event, accountId: null, account: "ghost" }), null);
});

test("an API key is sent once, never returned and never in a failure message", async () => {
  const input = { label: "Team", provider: "openai", apiKey: "sk-SECRET" };
  const calls = serve({ account: account("api_key", "openai", "team") }, 201);
  const added = await addApiKeyAccount(config, input);
  assert.equal(JSON.stringify(added).includes("SECRET"), false);
  assert.equal(calls.length, 1);
  assert.equal(calls[0][0], "http://127.0.0.1:1/accounts/api-key");
  assert.equal(calls[0][1].method, "POST");
  assert.deepEqual(JSON.parse(calls[0][1].body), input);
  serve({ error: "bad label" }, 400);
  const error = await addApiKeyAccount(config, input).catch((e) => e);
  assert.ok(error.message.includes("bad label"));
  assert.equal(error.message.includes("SECRET"), false);
});

test("selection, session and delete use their routes; only API-key accounts are deletable", async () => {
  const calls = serve({ accountId: "subscription/claude/work", source: "session", account: null, unavailable: false });
  assert.equal((await fetchAccountSelection(config, { sessionId: "s 1", project: "/p" })).source, "session");
  await putSessionAccount(config, "s1", "subscription/claude/work");
  await putSessionAccount(config, "s1", "subscription/claude/work", { threadStarted: false });
  await removeApiKeyAccount(config, "api_key/openai/team");
  await assert.rejects(removeApiKeyAccount(config, "subscription/claude/work"));
  assert.deepEqual(calls.map(([url, init]) => [init.method, url.replace("http://127.0.0.1:1", "")]), [
    ["GET", "/accounts/selection?sessionId=s+1&project=%2Fp"],
    ["PUT", "/accounts/session/s1"],
    ["PUT", "/accounts/session/s1"],
    ["DELETE", "/accounts/api-key/openai/team"],
  ]);
  assert.deepEqual(JSON.parse(calls[1][1].body), { accountId: "subscription/claude/work" });
  assert.deepEqual(JSON.parse(calls[2][1].body), { accountId: "subscription/claude/work", threadStarted: false });
});

test("the engine's same-home refusal is a typed conflict", async () => {
  serve(
    {
      error: "different config home",
      code: ACCOUNT_HOME_MISMATCH,
      action: "new_session",
      currentAccountId: "subscription/claude/work",
      requestedAccountId: "subscription/claude/personal",
    },
    409,
  );
  const error = await putSessionAccount(config, "s1", "subscription/claude/personal").catch((e) => e);
  assert.ok(error instanceof AccountsRequestError);
  assert.deepEqual(accountHomeConflict(error), {
    requestedAccountId: "subscription/claude/personal",
    currentAccountId: "subscription/claude/work",
  });
  assert.equal(accountHomeConflict(new Error("boom")), null);
});

test("the active auth method warns about an environment key and ignores unknown methods", async () => {
  serve({ auth: { provider: "claude", method: "api_key_env", warnings: ["An API key in the environment overrides the login."] } });
  const parsed = await fetchSessionAuthMethod(config, "s 1");
  assert.equal(parsed.method, "api_key_env");
  assert.equal(parsed.warnings.length, 1);
  assert.equal(describeAuthMethod(parsed), "API key from the environment");
  const subscription = parseSessionAuthMethod({ method: "subscription", label: "Work", strippedEnv: ["SOME_KEY", 3] });
  assert.equal(describeAuthMethod(subscription), "Subscription login · Work");
  assert.deepEqual(subscription.strippedEnv, ["SOME_KEY"]);
  assert.equal(parseSessionAuthMethod({ method: "mystery" }), null);
  assert.equal(parseSessionAuthMethod(null), null);
});

test("a handoff summary carries recent turns and the capped account", () => {
  const text = buildHandoffSummary(
    [
      { $kind: "user", content: "fix the bug" },
      { $kind: "system", content: "ignored" },
      { $kind: "assistant", content: "done" },
    ],
    "Work",
  );
  for (const part of ["Work", "User: fix the bug", "Assistant: done"]) assert.ok(text.includes(part), part);
  assert.equal(text.includes("ignored"), false);
});

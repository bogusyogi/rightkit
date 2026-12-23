import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import RateLimitBanner from "../dist/components/app/RateLimitBanner.js";
import AccountModelPicker from "../dist/components/app/AccountModelPicker.js";
import { AuthMethodLine, AccountSwitchNotice, SubscriptionUsageNotice } from "../dist/components/app/AccountNotices.js";
import ContextUsageMeter from "../dist/components/app/ContextUsageMeter.js";
import { ContextUsageMeterInline } from "../dist/components/app/composerIsland/ContextUsageMeterInline.js";
import { LastTurnUsageBreakdown } from "../dist/components/app/composerIsland/LastTurnUsageBreakdown.js";

const render = (component, props) => renderToStaticMarkup(h(component, props));
const has = (html, ...texts) => texts.forEach((text) => assert.ok(html.includes(text), text));
const lacks = (html, ...texts) => texts.forEach((text) => assert.ok(!html.includes(text), text));
const noop = () => {};

const account = (slug, label, ready = true, kind = "subscription") => ({
  id: `${kind}/claude/${slug}`, label, kind, provider: "claude", email: null, organization: null, ready,
});
const accounts = [account("a", "Work"), account("b", "Personal")];
const limit = (over = {}) => ({
  sessionId: "s1", provider: "claude", account: "Work", accountId: null, accountKind: null, email: null,
  organization: null, status: "rejected", rateLimitType: null, resetsAt: null, utilization: 1, ...over,
});
const banner = (event, list = accounts) => render(RateLimitBanner, { accounts: list, event, onContinueOnAccount: noop });

test("a capped account is named and only other accounts are offered", () => {
  const html = banner(limit());
  has(html, "Account Work capped until later", "Continue on account Personal", 'role="alert"');
  lacks(html, "Continue on account Work");
});

test("a capped API key account is matched by id and named by its label", () => {
  const api = account("team", "Team", true, "api_key");
  const html = banner(limit({ account: "something else", accountId: api.id, accountKind: "api_key" }), [...accounts, api]);
  has(html, "Account Team capped", "Continue on account Work");
  lacks(html, "Continue on account Team");
});

test("accounts that are not ready are not offered", () => {
  const html = banner(limit(), [...accounts, account("c", "Spare", false)]);
  has(html, "Continue on account Personal");
  lacks(html, "Continue on account Spare");
});

test("no banner unless the request was rejected", () => {
  assert.equal(banner(limit({ status: "warning", utilization: 0.9 })), "");
});

test("the picker marks the selected account and model pair", () => {
  const html = render(AccountModelPicker, {
    accounts, models: [{ id: "opus", label: "Opus" }],
    selectedAccountId: "subscription/claude/b", selectedModelId: "opus", onSelect: noop,
  });
  has(html, 'aria-label="Opus on Personal" aria-pressed="true"', 'aria-label="Opus on Work" aria-pressed="false"');
});

const auth = { method: "api_key_env", label: null, strippedEnv: [], warnings: [] };

test("the auth line shows the method and warns that the environment overrides the login", () => {
  const html = render(AuthMethodLine, {
    auth: { ...auth, warnings: ["ANTHROPIC_API_KEY is set in the environment and overrides a subscription login."] },
  });
  has(html, "Auth: API key from the environment", 'data-testid="auth-warning"', "ANTHROPIC_API_KEY");
});

test("credential variables stripped under a managed profile are listed without a warning", () => {
  const html = render(AuthMethodLine, {
    auth: { ...auth, method: "subscription", label: "Work", strippedEnv: ["ANTHROPIC_API_KEY"] },
  });
  has(html, "Subscription login · Work", 'data-testid="auth-env-stripped"', "ANTHROPIC_API_KEY");
  lacks(html, 'data-testid="auth-warning"');
});

test("no account switch notice without a conflict", () => {
  assert.equal(render(AccountSwitchNotice, { conflict: null, accounts: [], onStartNewSession: noop, onDismiss: noop }), "");
});

test("no subscription notice without a subscription account", () => {
  assert.equal(render(SubscriptionUsageNotice, { accounts: [account("team", "Team", true, "api_key")] }), "");
});

const none = { contextPercent: 0, contextTokens: 0, promptTokens: 0, completionTokens: 0, cacheReadTokens: 0, cacheCreationTokens: 0, costUsd: 0 };
const full = { contextPercent: 0.42, promptTokens: 1200, completionTokens: 300, cacheReadTokens: 500, cacheCreationTokens: 100, contextTokens: 2000, costUsd: 0.1234 };
const meter = (over) => render(ContextUsageMeter, { ...none, ...over });
const inline = (over) => render(ContextUsageMeterInline, { ...none, ...over });
const breakdown = ["42%", "Prompt 1.2k", "Completion 300", "Cache 600", "Context 2.0k", "$0.1234"];

test("no usage meter before the first usage update", () => {
  assert.equal(meter({}), "");
});

test("a cost-only update shows a calm 0% bar", () => {
  has(meter({ costUsd: 0.0001 }), "0%", "Est. $0.0001", "bg-accent-2");
});

test("the meter shows the rounded percent and the token breakdown", () => {
  has(meter(full), ...breakdown);
});

test("the meter omits Context until context tokens are reported", () => {
  const html = meter({ contextPercent: 0.1, promptTokens: 500 });
  lacks(html, "Context 0");
  has(html, "Prompt 500");
});

test("the meter states no auto-compact or remaining capacity", () => {
  lacks(meter({ contextPercent: 0.9, promptTokens: 2000, contextTokens: 2000, costUsd: 0.5 }), "tokens remaining", "Auto-compact");
});

test("the meter clamps the percent to 0-100", () => {
  has(meter({ contextPercent: 1.5, promptTokens: 10 }), 'aria-valuenow="100"', 'bg-accent"');
});

test("the meter clamps a negative percent to 0", () => {
  has(meter({ contextPercent: -0.4, promptTokens: 10 }), 'aria-valuenow="0"', "0%");
});

test("the meter warns once usage passes 50 percent", () => {
  has(meter({ contextPercent: 0.6, promptTokens: 10 }), "bg-warning");
});

test("the meter does not warn at exactly 50 percent", () => {
  lacks(meter({ contextPercent: 0.5, promptTokens: 10 }), "bg-warning");
});

test("the composer meter shows the breakdown", () => {
  has(inline(full), ...breakdown);
});

test("the composer meter omits Context until context tokens are reported", () => {
  const html = inline({ contextPercent: 0.1, promptTokens: 500 });
  lacks(html, "Context 0");
  has(html, "Prompt 500");
});

test("the composer meter states no auto-compact or remaining capacity", () => {
  lacks(inline({ contextPercent: 0.9, promptTokens: 2000, contextTokens: 2000, costUsd: 0.5 }), "tokens remaining", "Auto-compact");
});

test("the composer meter clamps the percent to 100", () => {
  has(inline({ contextPercent: 1.5, promptTokens: 10 }), 'aria-valuenow="100"');
});

test("the composer meter clamps a negative percent to 0", () => {
  has(inline({ contextPercent: -0.2, promptTokens: 10 }), 'aria-valuenow="0"');
});

test("the last turn shows its input, output, cache, cost and context", () => {
  const html = render(LastTurnUsageBreakdown, {
    usage: { inputTokens: 1200, outputTokens: 300, cacheReadTokens: 100, cacheCreationTokens: 50, costUsd: 0.1234, contextTokens: 1500, contextPercent: 0.42 },
  });
  has(html, "Last turn", "In 1.2k", "Out 300", "Cache read 100", "Cache write 50", "Est. $0.1234", "Context 1.5k", "42%");
});

test("an all-zero turn shows nothing", () => {
  const usage = { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheCreationTokens: 0, costUsd: 0, contextTokens: 0, contextPercent: 0 };
  assert.equal(render(LastTurnUsageBreakdown, { usage }), "");
});

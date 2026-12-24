import { accountForRateLimit, type Account, type RateLimitEvent } from "@rightkit/agent-ui-core/lib/accounts/accounts";

export interface ContextUsageInput {
  contextPercent: number;
  contextTokens: number;
  promptTokens: number;
  completionTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
  costUsd: number;
}

/** Clamped usage figures, the rounded percentage and whether there is anything to show. */
export function contextUsage(input: ContextUsageInput) {
  const usage = {
    contextPercent: Math.max(0, Math.min(1, input.contextPercent)),
    contextTokens: Math.max(0, input.contextTokens),
    promptTokens: Math.max(0, input.promptTokens),
    completionTokens: Math.max(0, input.completionTokens),
    cacheTokens: Math.max(0, input.cacheReadTokens + input.cacheCreationTokens),
  };
  const percent = Math.round(usage.contextPercent * 100);
  const totalTokens = usage.contextTokens + usage.promptTokens + usage.completionTokens + usage.cacheTokens;
  const hasUsage =
    usage.contextTokens > 0 ||
    usage.promptTokens > 0 ||
    usage.completionTokens > 0 ||
    usage.cacheTokens > 0 ||
    input.costUsd > 0;
  return { usage, percent, totalTokens, hasUsage };
}

/** The capped account's name and the accounts a rejected turn can continue on. */
export function rateLimitChoices(event: RateLimitEvent, accounts: Account[]) {
  const capped = accountForRateLimit(accounts, event);
  return {
    name: capped?.label ?? event.account,
    others: accounts.filter((account) => account.id !== capped?.id && account.ready),
  };
}

/** A rate limit is announced only once a request was refused. */
export function cappedRateLimit(event: RateLimitEvent | null): RateLimitEvent | null {
  return event?.status === "rejected" ? event : null;
}

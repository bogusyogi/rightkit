export interface UsageState {
  promptTokens: number
  completionTokens: number
  cacheReadTokens: number
  cacheCreationTokens: number
  costUsd: number
}

export const EMPTY_USAGE: UsageState = {
  promptTokens: 0,
  completionTokens: 0,
  cacheReadTokens: 0,
  cacheCreationTokens: 0,
  costUsd: 0,
}

export function totalTokens(usage: UsageState): number {
  return usage.promptTokens + usage.completionTokens + usage.cacheReadTokens + usage.cacheCreationTokens
}

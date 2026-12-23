import type { ScheduleDraft } from "@rightkit/agent-ui-hooks/hooks/useRuntimeAggregates";

export const scheduleTimeZoneOptions = [
  "UTC",
  "UTC-12:00",
  "UTC-08:00",
  "UTC-05:00",
  "UTC+00:00",
  "UTC+01:00",
  "UTC+05:30",
  "UTC+08:00",
  "UTC+09:00",
  "UTC+10:00",
  "America/New_York",
  "America/Chicago",
  "America/Los_Angeles",
  "Europe/London",
  "Europe/Berlin",
  "Asia/Kolkata",
  "Asia/Tokyo",
  "Australia/Sydney",
];

export function canSaveScheduleDraft(draft: ScheduleDraft, pending: boolean): boolean {
  return draft.cronExpr.trim().length > 0 && draft.prompt.trim().length > 0 && !pending;
}

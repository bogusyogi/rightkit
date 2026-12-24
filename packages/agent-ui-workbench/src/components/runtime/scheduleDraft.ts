import { useState } from "react";
import type { ScheduleRow } from "@rightkit/agent-ui-core/lib/types";
import type { ScheduleDraft } from "@rightkit/agent-ui-hooks/hooks/useRuntimeAggregates";
import { SCHEDULE_DELIVERY_KINDS } from "@rightkit/agent-ui-core/hooks/runtime/useSchedulesRuntime";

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

/** The id of a saved entry is fixed while it is edited. */
export function scheduleIdFixed(draft: { editingId?: string | null }): boolean {
  return Boolean(draft.editingId);
}

export function isScheduleDraftPending(pendingId: string | null, draft: ScheduleDraft): boolean {
  return pendingId === "create" || pendingId === `edit:${draft.editingId}`;
}

export function scheduleRowState(pendingId: string | null, schedule: ScheduleRow) {
  const timeZone = schedule.timeZone || "UTC";
  return {
    timeZone,
    timeZoneOptions: scheduleTimeZoneOptions.includes(timeZone)
      ? scheduleTimeZoneOptions
      : [timeZone, ...scheduleTimeZoneOptions],
    zoneBusy: pendingId === `tz:${schedule.id}`,
    editBusy: pendingId === `edit:${schedule.id}`,
    runDisabled: pendingId === `run:${schedule.id}` || Boolean(schedule.paused),
    pauseBusy: pendingId === `pause:${schedule.id}` || pendingId === `resume:${schedule.id}`,
    deleteBusy: pendingId === schedule.id,
  };
}

export function useScheduleDelete(onDelete: (id: string) => void) {
  const [pendingDelete, setPendingDelete] = useState<string | null>(null);
  const confirmDelete = () => {
    if (pendingDelete) onDelete(pendingDelete);
    setPendingDelete(null);
  };
  return { pendingDelete, setPendingDelete, confirmDelete };
}

/** The delivery choices of a schedule editor, none first. */
export const SCHEDULE_EDITOR_DELIVERY_KINDS = ["none", ...SCHEDULE_DELIVERY_KINDS] as const;

/** The delivery choices of a recipe schedule, none last. */
export const RECIPE_SCHEDULE_DELIVERY_KINDS = [...SCHEDULE_DELIVERY_KINDS, "none" as const] as const;

const AUDIT_EVENTS_SHOWN = 6;
const RUNS_SHOWN = 3;

export function recentScheduleAudit<Event>(events: readonly Event[]): Event[] {
  return events.slice(0, AUDIT_EVENTS_SHOWN);
}

export function recentScheduleRuns<Run>(runs: readonly Run[]): Run[] {
  return runs.slice(0, RUNS_SHOWN);
}

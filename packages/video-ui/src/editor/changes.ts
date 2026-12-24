/**
 * Stored auto-edit plans as a review list: editorial grouping, the state of each item and its takes.
 * Pure; the host words the groups and states.
 */
import type { CutPreset, PlanItem, PlanTake, StoredPlan } from "../lib/media.js";

export type ReviewPlan = StoredPlan & { config?: { cuts?: { preset?: CutPreset } } };
export type ChangeGroupId = "retakes" | "pacing" | "structure";
export type ChangeState = "suggested" | "on_timeline" | "applied";
export type ChangeReview = { reject?: string[]; accept?: string[]; takes?: Record<string, number> };

const PACING_KINDS = ["silence", "long_pause", "breath", "low_energy", "off_mic"];

export function changeGroupOf(item: PlanItem): ChangeGroupId {
  const kind = item.kind ?? "";
  if (kind.includes("retake")) return "retakes";
  return PACING_KINDS.includes(kind) ? "pacing" : "structure";
}

export const planItems = (plans: StoredPlan[]): PlanItem[] => plans.flatMap((p) => p.items ?? []);

/** No item and no take group in any plan. */
export const hasNoChanges = (plans: StoredPlan[]) =>
  planItems(plans).length === 0 && plans.every((p) => (p.take_groups ?? []).length === 0);

export const pendingChangeCount = (plans: StoredPlan[]) => planItems(plans).filter((i) => i.tier === "suggest").length;

/** Non-empty groups in review order, each item with the plan it came from. */
export function changeGroups(plans: StoredPlan[]): { id: ChangeGroupId; rows: { plan: ReviewPlan; item: PlanItem }[] }[] {
  return (["retakes", "pacing", "structure"] as const)
    .map((id) => ({
      id,
      rows: plans.flatMap((plan) =>
        (plan.items ?? [])
          .filter((item) => changeGroupOf(item) === id)
          .map((item) => ({ plan: plan as ReviewPlan, item })),
      ),
    }))
    .filter((g) => g.rows.length > 0);
}

export function changeState(item: PlanItem): ChangeState {
  if (item.tier === "suggest") return "suggested";
  return (item.out?.length ?? 0) > 0 ? "on_timeline" : "applied";
}

/** Where on the timeline the item is, in ms. */
export const changeAtMs = (item: PlanItem) => item.at_ms ?? item.start_ms;

export const takeGroupOf = (plan: StoredPlan, item: PlanItem) =>
  item.take ? plan.take_groups?.find((g) => g.id === item.take?.group) : undefined;

export const isCurrentTake = (take: PlanTake, group: { chosen: number }) =>
  take.chosen === true || take.index === group.chosen;

/** The cut preset the plan was made with, so a review re-resolves it the same way. */
export const planCutPreset = (plan: ReviewPlan): CutPreset => plan.config?.cuts?.preset ?? "natural";

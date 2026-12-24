import { useEffect, useState } from "react";
import { useAttentionStore } from "@rightkit/agent-ui-core/state/attentionStore";
import type { AttentionState, DaemonConfig, QuietHoursWindow } from "@rightkit/agent-ui-core/lib/types";
import { atLeastOne, atLeastZero } from "@rightkit/agent-ui-core/lib/utils";

/** Every state, most urgent first. */
export const ATTENTION_STATE_ORDER: readonly AttentionState[] = [
  "needsInput",
  "failed",
  "working",
  "unread",
  "snoozed",
  "complete",
];

/** States a user may set by hand. Snoozing is left out because it needs an end time. */
export const SETTABLE_ATTENTION_STATES: readonly AttentionState[] = [
  "unread",
  "working",
  "needsInput",
  "failed",
  "complete",
];

/** An action is blocked without an engine to ask and while that same action is in flight. */
export function attentionActionBlocked(config: object | null, pending: string | null, action: string): boolean {
  return !config || pending === action;
}

/** Attention panel state: loading, policy and quiet-hours drafts, density. */
export function useAttentionPanel({ config, workspaceRoot }: { config: DaemonConfig | null; workspaceRoot: string }) {
  const list = useAttentionStore((state) => state.list);
  const banner = useAttentionStore((state) => state.banner);
  const density = useAttentionStore((state) => state.density);
  const policy = useAttentionStore((state) => state.policy);
  const quietHours = useAttentionStore((state) => state.quietHours);
  const pending = useAttentionStore((state) => state.pending);
  const error = useAttentionStore((state) => state.error);
  const loadItems = useAttentionStore((state) => state.loadItems);
  const setItemState = useAttentionStore((state) => state.setItemState);
  const snoozeItem = useAttentionStore((state) => state.snoozeItem);
  const unsnoozeItem = useAttentionStore((state) => state.unsnoozeItem);
  const loadDensity = useAttentionStore((state) => state.loadDensity);
  const setDensityMode = useAttentionStore((state) => state.setDensityMode);
  const loadPolicy = useAttentionStore((state) => state.loadPolicy);
  const savePolicy = useAttentionStore((state) => state.savePolicy);
  const loadQuietHours = useAttentionStore((state) => state.loadQuietHours);
  const saveQuietHours = useAttentionStore((state) => state.saveQuietHours);
  const resolveDeeplinkTarget = useAttentionStore((state) => state.resolveDeeplinkTarget);
  const loadBanner = useAttentionStore((state) => state.loadBanner);

  const [resolvedPath, setResolvedPath] = useState<string | null>(null);
  const [quietHoursEnabled, setQuietHoursEnabled] = useState(false);
  const [quietHoursText, setQuietHoursText] = useState("");
  const [quietHoursError, setQuietHoursError] = useState<string | null>(null);
  const [policyEnabled, setPolicyEnabled] = useState(true);
  const [policyQuietSpam, setPolicyQuietSpam] = useState(true);
  const [policyMaxItems, setPolicyMaxItems] = useState(50);
  const [policyPersistHours, setPolicyPersistHours] = useState(24);

  useEffect(() => {
    if (!config || !workspaceRoot.trim()) return;
    void loadItems(config, workspaceRoot);
    void loadDensity(config, workspaceRoot);
    void loadPolicy(config, workspaceRoot);
    void loadQuietHours(config, workspaceRoot);
    void loadBanner(config, workspaceRoot);
  }, [config, workspaceRoot, loadItems, loadDensity, loadPolicy, loadQuietHours, loadBanner]);

  useEffect(() => {
    if (!policy) return;
    setPolicyEnabled(policy.enabled);
    setPolicyQuietSpam(policy.quietProgressSpam);
    setPolicyMaxItems(policy.maxItemsPerSession);
    setPolicyPersistHours(policy.persistCompleteForHours);
  }, [policy]);

  useEffect(() => {
    if (!quietHours) return;
    setQuietHoursEnabled(quietHours.enabled);
    setQuietHoursText(quietHours.windows.map((w) => `${w.start}-${w.end}`).join(", "));
  }, [quietHours]);

  const counts = list?.counts;
  const currentDensity = density?.density ?? list?.density ?? "normal";

  const needsDecisionCount = counts ? counts.needsInput + counts.failed : 0;
  const actions = {
    openBanner: async () => {
      const deeplink = banner?.deeplink;
      if (!config || !deeplink) return;
      const result = await resolveDeeplinkTarget(config, workspaceRoot, deeplink.target, deeplink.params);
      setResolvedPath(result?.path ?? null);
    },
    setDensity: (mode: Parameters<typeof setDensityMode>[2]) =>
      config && void setDensityMode(config, workspaceRoot, mode),
    setState: (itemId: string, state: Parameters<typeof setItemState>[3]) =>
      config && void setItemState(config, workspaceRoot, itemId, state),
    snoozeForHour: (itemId: string) =>
      config &&
      void snoozeItem(config, workspaceRoot, itemId, new Date(Date.now() + 60 * 60 * 1000).toISOString()),
    unsnooze: (itemId: string) => config && void unsnoozeItem(config, workspaceRoot, itemId),
    savePolicyDraft: () =>
      config &&
      void savePolicy(config, {
        workspaceRoot,
        enabled: policyEnabled,
        quietProgressSpam: policyQuietSpam,
        maxItemsPerSession: policyMaxItems,
        persistCompleteForHours: policyPersistHours,
      }),
    saveQuietHoursDraft: () => {
      if (!config) return;
      const windows = parseQuietHoursWindows(quietHoursText);
      // Saving what could be read would drop the rest and empty the field.
      const unread = quietHoursSegments(quietHoursText).find((segment) => !parseQuietHoursWindows(segment).length);
      if (unread) {
        setQuietHoursError(`Quiet hours were not saved: "${unread}" is not a window. Write HH:MM-HH:MM, for example 22:00-07:00.`);
        return;
      }
      setQuietHoursError(null);
      void saveQuietHours(config, { workspaceRoot, enabled: quietHoursEnabled, windows });
    },
  };

  const blockedFor = (action: string) => attentionActionBlocked(config, pending, action);

  return {
    blocked: {
      density: blockedFor("set-density"),
      banner: blockedFor("deeplink"),
      savePolicy: blockedFor("save-policy"),
      saveQuietHours: blockedFor("save-quiet-hours"),
    },
    isStateBlocked: (itemId: string) => blockedFor(`state:${itemId}`),
    list,
    banner,
    density,
    policy,
    pending,
    /** Whether that action on that item is in flight. */
    isItemPending: (action: "state" | "snooze" | "unsnooze", itemId: string) => pending === `${action}:${itemId}`,
    /** A snoozed item offers to wake it, any other to snooze it for an hour. */
    snoozeControl: (item: { id: string; state: AttentionState }) => {
      const snoozed = item.state === "snoozed";
      const action = snoozed ? "unsnooze" : "snooze";
      return {
        snoozed,
        pending: pending === `${action}:${item.id}`,
        blocked: blockedFor(`${action}:${item.id}`),
        run: () => (snoozed ? actions.unsnooze(item.id) : actions.snoozeForHour(item.id)),
      };
    },
    error: quietHoursError ?? error,
    setItemState,
    snoozeItem,
    unsnoozeItem,
    setDensityMode,
    savePolicy,
    saveQuietHours,
    resolveDeeplinkTarget,
    resolvedPath,
    setResolvedPath,
    quietHoursEnabled,
    setQuietHoursEnabled,
    quietHoursText,
    setQuietHoursText,
    policyEnabled,
    setPolicyEnabled,
    policyQuietSpam,
    setPolicyQuietSpam,
    policyMaxItems,
    setPolicyMaxItems: (raw: string) => setPolicyMaxItems(atLeastOne(raw)),
    policyPersistHours,
    setPolicyPersistHours: (raw: string) => setPolicyPersistHours(atLeastZero(raw)),
    counts,
    currentDensity,
    needsDecisionCount,
    actions,
  };
}

function quietHoursSegments(input: string): string[] {
  return input
    .split(/[,\n]/)
    .map((segment) => segment.trim())
    .filter(Boolean);
}

export function parseQuietHoursWindows(input: string): QuietHoursWindow[] {
  return quietHoursSegments(input)
    .map((segment) => {
      const match = segment.match(/^(\d{1,2}):(\d{2})\s*-\s*(\d{1,2}):(\d{2})$/);
      if (!match) return null;
      const [, fromHour, fromMinute, toHour, toMinute] = match;
      return { start: `${fromHour.padStart(2, "0")}:${fromMinute}`, end: `${toHour.padStart(2, "0")}:${toMinute}` };
    })
    .filter((window): window is QuietHoursWindow => window !== null);
}

import { CLI_PROVIDER_IDS, isLaunchableProvider } from "@rightkit/agent-ui-core/lib/cliProviders";
import type { CliProviderId } from "@rightkit/agent-ui-core/lib/types/cliProviders";

export const MAX_DEPTH_MIN = 1;
export const MAX_DEPTH_MAX = 4;
const DEFAULT_MAX_DEPTH = 2;

export interface ChildPolicyShape {
  allowedChildProviders: CliProviderId[];
  defaultChildProvider?: CliProviderId | null;
  permitModelProviderHints: boolean;
  maxDepth: number;
}

/** Null when the provider cannot be launched. A default that is no longer allowed is cleared. */
export function toggleAllowedChild<P extends ChildPolicyShape>(policy: P, id: CliProviderId): P | null {
  if (!isLaunchableProvider(id)) return null;
  const next = new Set<CliProviderId>(policy.allowedChildProviders);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  let defaultChild = policy.defaultChildProvider;
  if (defaultChild && !next.has(defaultChild)) defaultChild = null;
  return { ...policy, allowedChildProviders: Array.from(next), defaultChildProvider: defaultChild };
}

/** An empty string clears the default. Null when the provider is not an allowed, launchable one. */
export function withDefaultChild<P extends ChildPolicyShape>(policy: P, raw: string): P | null {
  if (raw === "") return { ...policy, defaultChildProvider: null };
  const id = raw as CliProviderId;
  if (!isLaunchableProvider(id) || !policy.allowedChildProviders.includes(id)) return null;
  return { ...policy, defaultChildProvider: id };
}

/** The allowed child providers, in catalogue order. */
export function allowedChildProviderIds(policy: ChildPolicyShape): CliProviderId[] {
  const allowed = new Set<CliProviderId>(policy.allowedChildProviders);
  return CLI_PROVIDER_IDS.filter((id) => allowed.has(id));
}

export function withMaxDepth<P extends ChildPolicyShape>(policy: P, depth: number): P {
  return { ...policy, maxDepth: Math.max(MAX_DEPTH_MIN, Math.min(MAX_DEPTH_MAX, Math.round(depth))) };
}

export function defaultChildPolicy() {
  return {
    allowedChildProviders: [],
    defaultChildProvider: null,
    roleRoutes: {},
    permitModelProviderHints: true,
    maxDepth: DEFAULT_MAX_DEPTH,
    maxParallelChildren: 4,
    maxParallelPerProvider: {},
  };
}

/** How far a delegation chain may reach at this depth. */
export function childDepthReach(maxDepth: number): "root" | "child" | "deeper" {
  if (maxDepth === 1) return "root";
  return maxDepth > 2 ? "deeper" : "child";
}

/** The policy editor's changes; a change the rules refuse is not reported. */
export function childPolicyEditor<Policy extends ChildPolicyShape>(
  policy: Policy,
  onChange: (policy: Policy) => void,
) {
  const apply = (next: Policy | null) => {
    if (next) onChange(next);
  };
  return {
    allowedIds: allowedChildProviderIds(policy),
    toggleAllowed: (id: Parameters<typeof toggleAllowedChild>[1]) => apply(toggleAllowedChild(policy, id)),
    setDefaultChild: (raw: string) => apply(withDefaultChild(policy, raw)),
    setMaxDepth: (depth: number) => onChange(withMaxDepth(policy, depth)),
    setPermitHints: (allowed: boolean) => onChange({ ...policy, permitModelProviderHints: allowed }),
    reset: () => onChange(defaultChildPolicy() as unknown as Policy),
  };
}

import type { PluginManifest } from "@rightkit/agent-ui-core/lib/types";

export function pluginCounts(plugins: readonly PluginManifest[]) {
  return { installed: plugins.length, enabled: plugins.filter((p) => p.enabled).length };
}

export type PluginPosture = "metadataOnly" | "restricted" | "loose" | "contained";

/** What a plugin contributes and the sandbox the daemon will actually run it in. */
export function pluginFacts(plugin: PluginManifest) {
  const isolation = plugin.sandbox?.isolation ?? "restrictedSubprocess";
  const restricted = isolation === "restrictedSubprocess";
  const metadataOnly = isolation === "metadataOnly";
  const allowAbsoluteEntry = Boolean(plugin.sandbox?.allowAbsoluteEntry);
  const posture: PluginPosture = metadataOnly
    ? "metadataOnly"
    : restricted
      ? "restricted"
      : allowAbsoluteEntry
        ? "loose"
        : "contained";
  const inheritsEnv = restricted ? false : (plugin.sandbox?.inheritEnv ?? true);
  const timeoutMs = restricted
    ? Math.min(plugin.sandbox?.timeoutMs ?? 30000, 15000)
    : (plugin.sandbox?.timeoutMs ?? 30000);
  const describedTools = plugin.providesTools.filter((name) => plugin.tools?.[name]?.description).length;
  const readOnlyTools = plugin.providesTools.filter((name) => plugin.tools?.[name]?.readOnly).length;
  const describedCommands = plugin.providesCommands.filter(
    (name) => plugin.commands?.[name]?.description || plugin.commands?.[name]?.usage,
  ).length;
  return {
    contributionCount: plugin.providesTools.length + plugin.providesCommands.length,
    describedTools,
    readOnlyTools,
    describedCommands,
    hasMetadata: Boolean(describedTools || readOnlyTools || describedCommands),
    promptCount: plugin.prompts?.filter((p) => p.body?.trim()).length ?? 0,
    restricted,
    metadataOnly,
    allowAbsoluteEntry,
    posture,
    timeoutMs,
    timeoutSeconds: Math.round(timeoutMs / 1000),
    inheritsEnv,
    allowedEnvCount: plugin.sandbox?.allowedEnv?.length ?? 0,
    deniedEnvCount: plugin.sandbox?.deniedEnv?.length ?? 0,
    stripsNetworkEnv: restricted || Boolean(plugin.sandbox?.stripNetworkEnv),
  };
}

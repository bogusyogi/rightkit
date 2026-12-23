import type { PluginManifest } from "@rightkit/agent-ui-core/lib/types";

export function pluginCounts(plugins: readonly PluginManifest[]) {
  return { installed: plugins.length, enabled: plugins.filter((p) => p.enabled).length };
}

/** What a plugin contributes and the sandbox the daemon will actually run it in. */
export function pluginFacts(plugin: PluginManifest) {
  const isolation = plugin.sandbox?.isolation ?? "restrictedSubprocess";
  const restricted = isolation === "restrictedSubprocess";
  const inheritsEnv = restricted ? false : (plugin.sandbox?.inheritEnv ?? true);
  return {
    contributionCount: plugin.providesTools.length + plugin.providesCommands.length,
    describedTools: plugin.providesTools.filter((name) => plugin.tools?.[name]?.description).length,
    readOnlyTools: plugin.providesTools.filter((name) => plugin.tools?.[name]?.readOnly).length,
    describedCommands: plugin.providesCommands.filter(
      (name) => plugin.commands?.[name]?.description || plugin.commands?.[name]?.usage,
    ).length,
    promptCount: plugin.prompts?.filter((p) => p.body?.trim()).length ?? 0,
    restricted,
    metadataOnly: isolation === "metadataOnly",
    allowAbsoluteEntry: Boolean(plugin.sandbox?.allowAbsoluteEntry),
    timeoutMs: restricted
      ? Math.min(plugin.sandbox?.timeoutMs ?? 30000, 15000)
      : (plugin.sandbox?.timeoutMs ?? 30000),
    inheritsEnv,
    allowedEnvCount: plugin.sandbox?.allowedEnv?.length ?? 0,
    deniedEnvCount: plugin.sandbox?.deniedEnv?.length ?? 0,
    stripsNetworkEnv: restricted || Boolean(plugin.sandbox?.stripNetworkEnv),
  };
}

import { useState } from "react";
import type { ProjectedPanel } from "../lib/pluginContributionProjection.js";
import type { PluginPanelComponent, PluginPanelProps } from "../lib/pluginContributionTypes.js";

/** What draws a projected panel; null while the plugin has registered nothing for it. */
export function resolvePluginPanel(
  panel: ProjectedPanel,
): { Component: PluginPanelComponent; props: PluginPanelProps } | null {
  const Component = panel.component as PluginPanelComponent | undefined;
  return Component ? { Component, props: { pluginId: panel.pluginId, panelId: panel.id } } : null;
}

/** Which of a plugin's panels is open. A panel that leaves the projection stops being shown. */
export function usePluginPanelSelection(
  panels: readonly ProjectedPanel[],
  onPanelSelect?: (panel: ProjectedPanel) => void,
) {
  const [selectedPanelId, setSelectedPanelId] = useState<string | null>(null);
  return {
    selectedPanelId,
    selectedPanel: panels.find((panel) => panel.id === selectedPanelId),
    selectPanel: (panel: ProjectedPanel) => {
      setSelectedPanelId(panel.id);
      onPanelSelect?.(panel);
    },
  };
}

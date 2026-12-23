import { useCallback, useState } from "react";
import type { SettingsToolsetsResponse, ToolGatewaySnapshot } from "@rightkit/agent-ui-core/lib/types";
import type { ToolsetDraft } from "../../components/settings/types.js";

export const emptyToolsetDraft: ToolsetDraft = {
  id: "",
  name: "",
  description: "",
  allowedTools: "",
  disallowedTools: "",
  readOnly: false,
  defaultBehavioralSkills: "",
};

/** State of the toolset settings: saved sets, the gateway snapshot and the draft being edited. */
export function useToolsetSettingsState() {
  const [settingsToolsets, setSettingsToolsets] = useState<SettingsToolsetsResponse | null>(null);
  const [toolGatewaySnapshot, setToolGatewaySnapshot] = useState<ToolGatewaySnapshot | null>(null);
  const [toolsetDraft, setToolsetDraft] = useState<ToolsetDraft>(emptyToolsetDraft);
  const [toolsetActionPending, setToolsetActionPending] = useState<string | null>(null);
  const [toolsetError, setToolsetError] = useState<string | null>(null);
  const clearToolsets = useCallback(() => {
    setSettingsToolsets(null);
    setToolGatewaySnapshot(null);
  }, []);
  return {
    settingsToolsets,
    setSettingsToolsets,
    toolGatewaySnapshot,
    setToolGatewaySnapshot,
    toolsetDraft,
    setToolsetDraft,
    toolsetActionPending,
    setToolsetActionPending,
    toolsetError,
    setToolsetError,
    clearToolsets,
  };
}

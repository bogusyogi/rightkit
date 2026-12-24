import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";
import type { InferenceSelection } from "@rightkit/agent-ui-core/lib/types/inference";
import {
  useConnectionProfilesStore,
  type ConnectionProfile,
  type EditableConnectionInput,
} from "@rightkit/agent-ui-core/state/connectionProfiles";
import { useEffect, useRef, useState } from "react";

export interface ConnectionEditorState {
  id: string | null;
  name: string;
  normalizedBaseUrl: string;
  protocol: "anthropic_compatible" | "openai_compatible";
  authKind: "api_key_header" | "bearer" | "none" | "x_api_key";
  authHeaderName: string;
  secret: string;
  trustPrivateNetwork: boolean;
  /** Not edited here; sent back as saved. */
  publicHeaders?: EditableConnectionInput["publicHeaders"];
  manualModelIds?: EditableConnectionInput["manualModelIds"];
}

const EMPTY_EDITOR: ConnectionEditorState = {
  id: null,
  name: "",
  normalizedBaseUrl: "",
  protocol: "openai_compatible",
  authKind: "none",
  authHeaderName: "",
  secret: "",
  trustPrivateNetwork: false,
};

function editorForProfile(profile: ConnectionProfile): ConnectionEditorState {
  return {
    ...EMPTY_EDITOR,
    id: profile.connectionId,
    name: profile.label,
    normalizedBaseUrl: profile.url ?? "",
    protocol: profile.protocol,
    authKind: profile.authKind,
    authHeaderName: profile.authHeaderName ?? "",
    trustPrivateNetwork: profile.trustPrivateNetwork ?? false,
    publicHeaders: profile.publicHeaders,
    manualModelIds: profile.manualModelIds,
  };
}

export function isRemoteUrl(url: string | undefined): boolean {
  if (!url) return false;
  try {
    return !["127.0.0.1", "localhost", "[::1]"].includes(new URL(url).hostname);
  } catch {
    return false;
  }
}

export interface UseConnectionSwitcherOptions {
  config: DaemonConfig | null;
  activeSelection?: InferenceSelection | null;
  onSelectionChange?: (selection: InferenceSelection) => void;
}

/** Profile loading, the popover's open state, the profile editor and two-step removal. */
export function useConnectionSwitcher({
  config,
  activeSelection = null,
  onSelectionChange,
}: UseConnectionSwitcherOptions) {
  const profiles = useConnectionProfilesStore((state) => state.profiles);
  const storeActiveProfileId = useConnectionProfilesStore((state) => state.activeProfileId);
  const loading = useConnectionProfilesStore((state) => state.loading);
  const pendingAction = useConnectionProfilesStore((state) => state.pendingAction);
  const error = useConnectionProfilesStore((state) => state.error);
  const load = useConnectionProfilesStore((state) => state.load);
  const selectProfile = useConnectionProfilesStore((state) => state.selectProfile);
  const save = useConnectionProfilesStore((state) => state.save);
  const remove = useConnectionProfilesStore((state) => state.remove);
  const probe = useConnectionProfilesStore((state) => state.probe);
  const [open, setOpen] = useState(false);
  const [editor, setEditor] = useState<ConnectionEditorState | null>(null);
  const [removeTarget, setRemoveTarget] = useState<string | null>(null);

  const selectionKey = activeSelection ? JSON.stringify(activeSelection) : "";
  const configRef = useRef(config);
  const selectionRef = useRef(activeSelection);
  configRef.current = config;
  selectionRef.current = activeSelection;
  useEffect(() => {
    void config?.token;
    void config?.url;
    void selectionKey;
    void load(configRef.current, selectionRef.current);
  }, [config?.token, config?.url, load, selectionKey]);

  const remoteMachine = isRemoteUrl(config?.url);

  const choose = (profileId: string) => {
    const selection = selectProfile(profileId);
    if (selection) onSelectionChange?.(selection);
    setOpen(false);
  };

  const newProfile = () => setEditor({ ...EMPTY_EDITOR });
  const editProfile = (profile: ConnectionProfile) => setEditor(editorForProfile(profile));

  const submitEditor = async () => {
    if (!editor) return;
    const input: EditableConnectionInput = {
      id: editor.id ?? undefined,
      name: editor.name.trim(),
      normalizedBaseUrl: editor.normalizedBaseUrl.trim(),
      protocol: editor.protocol,
      authKind: editor.authKind,
      authHeaderName: editor.authHeaderName.trim() || null,
      publicHeaders: editor.publicHeaders ?? {},
      manualModelIds: editor.manualModelIds ?? [],
      trustPrivateNetwork: editor.trustPrivateNetwork,
    };
    if (!input.name || !input.normalizedBaseUrl) return;
    if (editor.authKind === "api_key_header" && !editor.authHeaderName.trim()) return;
    if (await save(config, input, editor.secret)) setEditor(null);
  };

  const confirmRemove = async (profile: ConnectionProfile) => {
    if (removeTarget !== profile.id) {
      setRemoveTarget(profile.id);
      return;
    }
    setRemoveTarget(null);
    if (await remove(config, profile.id)) setEditor(null);
  };

  return {
    profiles,
    storeActiveProfileId,
    loading,
    pendingAction,
    error,
    probe,
    open,
    setOpen,
    editor,
    setEditor,
    removeTarget,
    remoteMachine,
    choose,
    newProfile,
    editProfile,
    submitEditor,
    confirmRemove,
  };
}

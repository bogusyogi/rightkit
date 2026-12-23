import type { RunTarget } from "../../hooks/useShellUiState.js";

export type OnboardingPanelProps = {
  status: string;
  workspaceRoot: string;
  runTarget: RunTarget;
  showAdvancedConnect: boolean;
  urlDraft: string;
  tokenDraft: string;
  onOpenWorkspace: () => void;
  onRunTarget: (target: RunTarget) => void;
  onRetryEngine: () => void;
  onToggleAdvanced: () => void;
  onUrlDraft: (value: string) => void;
  onTokenDraft: (value: string) => void;
  onConnect: () => void;
};

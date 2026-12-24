import type { Account } from "@rightkit/agent-ui-core/lib/accounts/accounts";
import type { CommandInfo, PermissionMode } from "@rightkit/agent-ui-core/lib/daemon";
import type { DriverKind, ExternalDriverKind, SkillItem } from "@rightkit/agent-ui-core/lib/types";
import type { GoalSnapshotV1 } from "@rightkit/agent-ui-core/lib/types";
import type { ConductorRuntimeModel } from "@rightkit/agent-ui-core/lib/conductorModels";
import type { ConductorOption as LibConductorOption } from "@rightkit/agent-ui-core/lib/conductorOptions";
import type { CatalogGroup, InferenceSelection } from "@rightkit/agent-ui-core/lib/types/inference";
import type { SubAgentState } from "@rightkit/agent-ui-core/hooks/useSubAgents";
import type { ComposerEditorHandle } from "@rightkit/agent-ui-hooks/hooks/useComposerEditorProjection";

// The conductor option shape lives in lib/conductorOptions.
export type ConductorOption = LibConductorOption;
export interface ComposerIslandProps {
  composerRef?: React.RefObject<HTMLTextAreaElement | ComposerEditorHandle | null>;
  commands: CommandInfo[];
  skills: SkillItem[];
  disabled: boolean;
  isWorking: boolean;
  queueLength: number;
  activeGoal: GoalSnapshotV1 | null;
  showGoalComposer: boolean;
  agents?: SubAgentState[];
  workspaceRoot: string;
  workspaces: string[];
  primaryModelLabel: string | null;
  modelUnavailable?: boolean;
  driverModelLabel?: string | null;
  conductorOptions: ConductorOption[];
  catalogGroups?: CatalogGroup[];
  activeSelection?: InferenceSelection | null;
  onSelectionChange?: (selection: InferenceSelection) => void;
  selectionSwitchDisabled?: boolean;
  selectionSwitchUnavailableReason?: string | null;
  activeConductor: DriverKind;
  onConductorChange: (kind: DriverKind) => void;
  onConductorModelSelect: (kind: ExternalDriverKind, modelId: string) => void;
  modelOptions: ConductorRuntimeModel[];
  supportsThinkingLevels: boolean;
  gitBranch: string | null;
  gitBranches: string[];
  branchSwitchPending: string | null;
  costUsd: number;
  contextPercent: number;
  usagePromptTokens: number;
  usageCompletionTokens: number;
  usageContextTokens: number;
  cacheReadTokens: number;
  usageCacheCreationTokens: number;
  usageNote?: string;
  permissionMode: PermissionMode | null;
  /** Compact the conversation. Rendered only when there is something to compact. */
  onCompact?: () => void;
  canCompact?: boolean;
  historyActive: boolean;
  showWorkspaceMenu: boolean;
  showBranchMenu: boolean;
  onSubmit: () => void;
  onInterrupt: () => void;
  permissionModes: PermissionMode[];
  onSelectPermissionMode: (mode: PermissionMode) => void;
  onPasteImages: (event: React.ClipboardEvent<HTMLTextAreaElement>) => void;
  onSetWorkspace: (path: string) => void;
  onToggleWorkspaceMenu: () => void;
  onToggleBranchMenu: () => void;
  onDismissMenus: () => void;
  onSwitchBranch: (branch: string) => void;
  onConductorModelChange: (modelId: string) => void;
  onToggleGoalComposer: () => void;
  onCreateGoal: (text: string) => void;
  onPauseGoal: () => void;
  onResumeGoal: () => void;
  onEditGoal: (text: string) => void;
  onClearGoal: () => void;
  onOpenAgentsPanel?: () => void;
  onOpenEnvironmentsPanel?: () => void;
  onOpenModelSettings: () => void;
  onOpenProviderSettings: () => void;
  onOpenWorkspace: () => void;
  /** Vendor accounts for the model menu. Omit to hide the account section. */
  accountPicker?: {
    accounts: Account[];
    selectedAccountId: string | null;
    projectDefaultAccountId: string | null;
    onSelectAccount: (accountId: string) => void;
    onSetProjectDefault: (accountId: string) => void;
  };
  /** Manual continuation after a rate-limit cap: new session on this account with a handoff. */
  onContinueOnAccount?: (accountId: string) => void;
}

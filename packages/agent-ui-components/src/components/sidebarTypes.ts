import type { ReactNode } from "react";
import type {
  DaemonConfig,
  DriverKind,
  ExecutionBackendRegistry,
  ExecutionWorkspaceRecord,
  ModelCatalogEntry,
  SessionRow,
} from "@rightkit/agent-ui-core/lib/types";

export type NewSessionControls = {
  driverKind: DriverKind;
  model: string;
  effort: "" | "low" | "medium" | "high";
  thinkingBudgetTokens: string;
  disableThinking: boolean;
  fableMode: boolean;
  executionBackend: string;
  executionWorkspaceId: string;
  allowedTools: string;
  disallowedTools: string;
};

export type SidebarProps = {
  sessions: SessionRow[];
  selectedId: string | null;
  workspaceRoot: string;
  connectionLabel: string;
  config: DaemonConfig | null;
  modelOptions: ModelCatalogEntry[];
  executionBackendRegistry: ExecutionBackendRegistry | null;
  executionWorkspaces: ExecutionWorkspaceRecord[];
  executionWorkspacePending: boolean;
  newSessionControls: NewSessionControls;
  search: string;
  searchPending: boolean;
  searchSnippets: Map<string, string[]>;
  onSelect: (id: string) => void;
  onDelete: (id: string) => void;
  onArchive?: (id: string) => void;
  onNewSession: (driverKind?: DriverKind) => void;
  onForkCurrentSession: () => void;
  onNewSessionControls: (controls: NewSessionControls) => void;
  onCreateExecutionWorkspace: () => void;
  onSearch: (query: string) => void;
  // Provided at the render site (AppBody), not by buildSidebarProps — optional
  // so the built prop bag stays valid without threading it through.
  onOpenSettings?: () => void;
  /** Wordmark in the footer. Default: the host's name. */
  brand?: ReactNode;
};

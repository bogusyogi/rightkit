import type { Pane } from "@rightkit/agent-ui-workbench/components/workbench/WorkbenchContentProps";
import type { AppShellHeaderProps as HeaderPropsBase } from "@rightkit/agent-ui-core/components/app/types";
import type { HealthResponse } from "@rightkit/agent-ui-core/lib/types";
import type { WorkbenchContentProps as PackageWorkbenchContentProps } from "@rightkit/agent-ui-workbench/components/workbench/WorkbenchContentProps";
import type { RuntimeTab } from "@rightkit/agent-ui-workbench/components/runtime/runtimePaneTypes";

export type AppShellHeaderProps = HeaderPropsBase;
export type WorkbenchContentProps = PackageWorkbenchContentProps<RuntimeTab>;

export type BuildHeaderPropsParams = {
  pane: Pane;
  selectedTitle: string | null;
  selectedWorkspaceRoot: string | null;
  workspaceRoot: string;
  engineReady: boolean;
  status: string;
  health: HealthResponse | null;
  selectedId: string | null;
  messagesLength: number;
  isWorking: boolean;
  onCompact: () => void;
};

export function buildHeaderTitle({
  pane,
  selectedTitle,
  workspaceRoot,
}: Pick<BuildHeaderPropsParams, "pane" | "selectedTitle" | "workspaceRoot">): string {
  if (pane === "terminal") return "Integrated Terminal";
  if (selectedTitle) return selectedTitle;
  if (workspaceRoot) return `Ready in ${workspaceRoot}`;
  return "Choose a workspace";
}

export function buildHeaderSubtitle({
  pane,
  selectedWorkspaceRoot,
  workspaceRoot,
  engineReady,
}: Pick<
  BuildHeaderPropsParams,
  "pane" | "selectedWorkspaceRoot" | "workspaceRoot" | "engineReady"
>): string {
  if (pane === "terminal") {
    return (
      selectedWorkspaceRoot ||
      workspaceRoot ||
      (engineReady ? "Open a terminal in the current project." : "Open a project folder to begin.")
    );
  }
  return (
    selectedWorkspaceRoot ||
    workspaceRoot ||
    (engineReady ? "Local engine ready" : "Open a project folder to begin.")
  );
}

export function buildHeaderProps(params: BuildHeaderPropsParams): AppShellHeaderProps {
  return {
    headerTitle: buildHeaderTitle(params),
    headerSubtitle: buildHeaderSubtitle(params),
    status: params.status,
    health: params.health,
    selected: params.selectedId ? { id: params.selectedId } : null,
    messagesLength: params.messagesLength,
    isWorking: params.isWorking,
    onCompact: params.onCompact,
  };
}

export function buildConnectionLabel(config: { url: string } | null): string {
  if (!config) return "disconnected";
  // The host as `fetch` reads it: in `http://localhost:80@evil.example` it is `evil.example`.
  let host = "";
  try {
    const url = new URL(config.url);
    if (url.protocol === "http:" || url.protocol === "https:") host = url.hostname.replace(/\.$/, "");
  } catch {
    // Not a URL: never reported as local.
  }
  if (!host) return "unreadable address";
  if (host === "127.0.0.1" || host === "localhost" || host === "[::1]") return "local engine";
  return host;
}

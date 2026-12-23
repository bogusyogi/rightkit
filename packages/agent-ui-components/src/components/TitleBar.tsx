import { DragRegion, IconButton } from "@rightkit/react-shell/react";
import { shellWindowAction } from "@rightkit/agent-ui-core/lib/shellWindow";
import Icon from "@rightkit/agent-ui-core/components/Icon";

type WindowAction = "minimize" | "toggle-maximize" | "close";

async function windowCommand(action: WindowAction): Promise<void> {
  try {
    await shellWindowAction(action);
  } catch {
    // Browser previews do not expose native window commands.
  }
}

// Uses the RightKit shell client's window commands (`createShell().window`).
export const captionAdapter = {
  minimize: () => windowCommand("minimize"),
  toggleMaximize: () => windowCommand("toggle-maximize"),
  close: () => windowCommand("close"),
};

export const captionLabels = {
  minimize: "Minimize window",
  maximize: "Maximize window",
  close: "Close window",
  enterFullscreen: "Enter fullscreen",
  exitFullscreen: "Exit fullscreen",
};

export type TitleBarPane = "session" | "tasks" | "runtime" | "terminal" | "memory";

const buttonClass =
  "cr-control-pill inline-flex h-6 w-6 items-center justify-center rounded-md border border-transparent bg-transparent text-text-3 hover:bg-panel-2 hover:text-text";

/** The title bar's leading column: sidebar toggle and session search. */
export function WindowHeader({
  sidebarCollapsed,
  onToggleSidebar,
  onOpenPalette,
}: {
  sidebarCollapsed: boolean;
  onToggleSidebar: () => void;
  onOpenPalette?: () => void;
}) {
  return (
    <DragRegion className="flex h-full w-full items-center gap-0.5 px-2">
      <IconButton
        label="Toggle sessions sidebar"
        title="Toggle sidebar"
        className={buttonClass}
        // The sidebar is visible when it is not collapsed, so that is the pressed state.
        pressed={!sidebarCollapsed}
        onClick={onToggleSidebar}
      >
        <Icon name="panel" size={14} />
      </IconButton>
      {onOpenPalette ? (
        <IconButton label="Search sessions" title="Search" className={buttonClass} onClick={onOpenPalette}>
          <Icon name="search" size={14} />
        </IconButton>
      ) : null}
    </DragRegion>
  );
}

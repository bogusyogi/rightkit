import type { ComponentType } from "react";

export type IconName =
  | "folder"
  | "filter"
  | "fork"
  | "settings"
  | "tasks"
  | "activity"
  | "plus"
  | "refresh"
  | "close"
  | "minimize"
  | "maximize"
  | "search"
  | "terminal"
  | "cloud"
  | "git"
  | "key"
  | "lock"
  | "send"
  | "spark"
  | "user"
  | "chevron"
  | "branch"
  | "server"
  | "panel"
  | "panel-right"
  | "edit"
  | "trash"
  | "more"
  | "pause"
  | "play"
  | "flag"
  | "download"
  | "upload"
  | "copy"
  | "check"
  | "attachment"
  | "file"
  | "command"
  | "model"
  | "queue"
  | "stop"
  | "clock"
  | "diff"
  | "alert"
  | "image"
  | "link"
  | "document"
  | "package"
  | "github"
  | "skill"
  | "sun"
  | "moon"
  | "browser"
  | "mic"
  | "target"
  | "shield"
  | "chat"
  | "check-circle"
  | "x-circle"
  | "inbox"
  | "code"
  | "run"
  | "laptop"
  | "selector"
  | "compose"
  | "caret-right"
  | "changes"
  | "arrow-up"
  | "archive"
  | "back"
  | "arrow-right"
  | "arrow-left"
  | "bug"
  | "pull-request"
  | "gear";

type IconProps = { name: IconName; size?: number };

// The host draws the icons. Hosts call setHostIcon() once at startup.
let current: ComponentType<IconProps> | undefined;
let warned = false;
export function setHostIcon(icon: ComponentType<IconProps>): void {
  current = icon;
}

export default function Icon(props: IconProps) {
  const HostIcon = current;
  if (HostIcon) return <HostIcon {...props} />;
  if (!warned) {
    warned = true;
    console.warn(
      `@rightkit/agent-ui-core: no icon component is registered, so "${props.name}" and every other icon draws nothing. Call setHostIcon() once at startup.`,
    );
  }
  return null;
}

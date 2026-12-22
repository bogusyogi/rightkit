// The provider workspace-ui's navs and headless host readers render inside, supplying this package's workspace host.
import { useMemo, type ComponentType, type ReactNode } from "react";
import { WorkspaceHostProvider } from "@rightkit/workspace-ui/host";
import { mailWorkspaceHost } from "./workspaceHost.js";

/** Supplies `mailWorkspaceHost` to everything below it, with the host app's `AccountSwitcher` when it passes one. */
export function MailWorkspaceProvider({
  children,
  AccountSwitcher,
}: {
  children?: ReactNode;
  AccountSwitcher?: ComponentType;
}) {
  const host = useMemo(
    () => (AccountSwitcher ? { ...mailWorkspaceHost, AccountSwitcher } : mailWorkspaceHost),
    [AccountSwitcher],
  );
  return <WorkspaceHostProvider host={host}>{children}</WorkspaceHostProvider>;
}

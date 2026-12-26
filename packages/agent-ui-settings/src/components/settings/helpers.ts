import type { PermissionMode } from "@rightkit/agent-ui-core/lib/daemon";
import type {
  McpServerRow,
  McpServerScope,
  McpServerType,
  PermissionRuleEffect,
} from "@rightkit/agent-ui-core/lib/types";

export function formatIsoTime(value: string) {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleString();
}

export function shortHash(value: string | undefined) {
  if (!value) return "missing";
  return value.length > 12 ? `${value.slice(0, 12)}...` : value;
}

export function mcpServerKey(server: Pick<McpServerRow, "scope" | "name">) {
  return `${server.scope}:${server.name}`;
}

export function describeMcpServer(server: McpServerRow) {
  if (server.config.type === "http" || server.config.type === "sse") {
    return server.config.url;
  }
  const args = server.config.args?.join(" ") ?? "";
  return `${server.config.command}${args ? ` ${args}` : ""}`;
}

export function mcpTrustLabel(preset: string | undefined): string {
  switch (preset) {
    case "local_process":
      return "local process";
    case "local_dev":
      return "local dev";
    case "remote_read_only":
      return "remote read-only";
    case "remote_full":
      return "remote full";
    case "remote_unreviewed":
      return "remote unreviewed";
    default:
      return preset || "unknown";
  }
}

export function defaultMcpTrustPreset(type: McpServerType): string {
  return type === "stdio" ? "local_process" : "local_dev";
}

/** The command and arguments a pending approval would run, one per line. */
export function mcpApprovalTarget(server: McpServerRow): string {
  const pending = server.approval?.pending;
  return pending ? [pending.command, ...pending.args].join("\n") : "";
}

/** Health of the read-only tool count shown on the MCP status card. */
export function mcpReadOnlyToolsTone(readOnlyToolCount: number): "pass" | "warn" {
  return readOnlyToolCount > 0 ? "pass" : "warn";
}

/** Health of the mutation opt-in shown on the MCP status card. */
export function mcpMutationOptInTone(mutatingRequiresOptIn: boolean): "pass" | "block" {
  return mutatingRequiresOptIn ? "pass" : "block";
}

/** Only a server waiting for approval can be approved. */
export function mcpNeedsApproval(server: McpServerRow): boolean {
  return server.approval?.status === "needs_approval";
}

/** Only remote servers have a sign-in. */
export function mcpSupportsSignIn(type: McpServerType): boolean {
  return type === "http" || type === "sse";
}

/** Changing the transport also resets the trust preset to that transport's default. */
export function mcpDraftWithType<Draft extends { type: McpServerType; trustPreset: string }>(
  draft: Draft,
  type: McpServerType,
): Draft {
  return { ...draft, type, trustPreset: defaultMcpTrustPreset(type) };
}

/** The config file a save in this scope writes, or null while it is not known. */
export function mcpTargetPath(
  scope: McpServerScope,
  workspaceConfigPath: string | null,
  userConfigPath: string,
): string | null {
  return (scope === "workspace" ? workspaceConfigPath : userConfigPath) || null;
}

/** A workspace server cannot be written without a workspace. */
export function mcpNeedsWorkspace(scope: McpServerScope, workspaceRoot: string): boolean {
  return scope === "workspace" && !workspaceRoot.trim();
}

/** Allowed channels (null when none are set) and whether mutating tools are allowed. */
export function mcpChannelSummary(server: McpServerRow) {
  const channels = server.channelPermissions?.allowedChannels;
  return {
    channels: channels?.length ? channels.join(", ") : null,
    allowMutating: Boolean(server.channelPermissions?.allowMutating),
  };
}

const READ_ONLY_TOOLS_SHOWN = 5;

export function mcpReadOnlyToolsPreview(tools: readonly string[]): string {
  return tools.slice(0, READ_ONLY_TOOLS_SHOWN).join(", ");
}

/** Which action on a server is in flight. */
export function mcpPending(pendingId: string | null, server: Pick<McpServerRow, "scope" | "name">) {
  const key = mcpServerKey(server);
  return {
    approving: pendingId === `approve:${key}`,
    signingIn: pendingId === `login:${key}`,
    probing: pendingId === `probe:${key}`,
    removing: pendingId === key,
  };
}

export function mcpSavePending(pendingId: string | null, draftName: string): boolean {
  return pendingId === draftName;
}

/** The path filters that limit when an instruction file applies. */
export function instructionFileFilters(file: { globs: readonly string[]; paths: readonly string[] }): string[] {
  return [...file.globs.map((glob) => `glob:${glob}`), ...file.paths.map((path) => `path:${path}`)];
}

/** Permission modes from the most to the least restrictive. */
export const PERMISSION_MODE_ORDER: readonly PermissionMode[] = ["plan", "ask", "accept-edits", "auto-safe", "bypass"];

export const PERMISSION_RULE_EFFECTS: readonly PermissionRuleEffect[] = ["deny", "ask", "allow"];

export function canImportPermissionRules(pending: unknown, json: string): boolean {
  return !pending && Boolean(json.trim());
}

/** Where a workspace keeps its state file; `appDir` is the app's own folder name. */
export function workspaceStatePath(workspaceRoot: string, appDir: string): string | null {
  return workspaceRoot ? `${workspaceRoot}/${appDir}/config.toml` : null;
}

export function configFingerprintPreview(fingerprint: string): string {
  return fingerprint.slice(0, 19);
}

/** A middleware row is locked while it is saving or the list is reloading. */
export function middlewareRowState(pendingId: string | null, id: string) {
  const saving = pendingId === id;
  return { saving, locked: saving || pendingId === "refresh" };
}

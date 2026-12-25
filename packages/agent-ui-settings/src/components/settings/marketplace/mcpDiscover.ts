import type { ConfiguredMcpServerProjection, McpRegistryServer, RegistryHealthProjection } from "@rightkit/agent-ui-core/lib/daemon/marketplaces";

export type McpInstallAgent = "claude" | "codex";

export type McpInstallScope = "user" | "project" | "local";

export interface McpInstallSelection {
  agent: McpInstallAgent;
  scope: McpInstallScope;
  cwd?: string;
  environment: Record<string, string>;
  headers: Record<string, string>;
}

export function transport(server: McpRegistryServer): "stdio" | "http" {
  return server.remotes.length > 0 ? "http" : "stdio";
}

export function transportLabel(server: McpRegistryServer): string {
  if (server.remotes.length > 0) return "HTTP";
  return server.packages[0]?.registryType || "stdio";
}

export function codexKey(name: string): string {
  return name.replace(/[^a-zA-Z0-9_-]/g, "-").replace(/-{2,}/g, "-").replace(/^-|-$/g, "");
}

/** The argument names exactly this package, optionally as `--flag=` value and with a version, tag or extra. */
function namesPackage(arg: string, identifier: string): boolean {
  const value = arg.replace(/^--?[\w-]+=/, "");
  return value.startsWith(identifier) && /^($|@|==|>=|~=|:|\[)/.test(value.slice(identifier.length));
}

export function isInstalled(
  server: McpRegistryServer,
  installedServers: ConfiguredMcpServerProjection[],
  agent: McpInstallAgent,
): boolean {
  const rows = installedServers.filter((item) => (item.agent ?? "claude") === agent);
  if (server.remotes.length > 0) {
    return rows.some((item) => item.url === server.remotes[0]?.url);
  }
  const identifier = server.packages[0]?.identifier;
  return identifier
    ? rows.some((item) => item.args?.some((arg) => namesPackage(arg, identifier)))
    : false;
}

export function mcpRowState(
  server: McpRegistryServer,
  installedServers: ConfiguredMcpServerProjection[],
  agent: McpInstallAgent,
  operationLoading: string | null,
) {
  const installed = isInstalled(server, installedServers, agent);
  const pending = operationLoading === server.name;
  return { installed, pending, canInstall: !installed && !pending };
}

export interface McpDiscoverPanelProps {
  projectCwd?: string;
  query: string;
  results: McpRegistryServer[];
  popularResults?: McpRegistryServer[];
  selectedServer?: McpRegistryServer | null;
  installedServers?: ConfiguredMcpServerProjection[];
  health?: RegistryHealthProjection | null;
  searching?: boolean;
  refreshing?: boolean;
  operationLoading?: string | null;
  installAgent?: McpInstallAgent;
  installScope?: McpInstallScope;
  onQueryChange: (query: string) => void;
  onAgentChange?: (agent: McpInstallAgent) => void;
  onScopeChange?: (scope: McpInstallScope) => void;
  onRefresh?: () => void;
  onSelect: (server: McpRegistryServer) => void;
  onClearSelection?: () => void;
  onInstall: (server: McpRegistryServer, selection: McpInstallSelection) => void | Promise<void>;
  onImportClaudeDesktop?: () => void | Promise<void>;
  onImportJson?: (file: File) => void | Promise<void>;
}

/** Where installing a server writes: an HTTP server has no local entry; else the key it gets and its scope. */
export function mcpInstallTarget<Server extends Parameters<typeof transport>[0] & { name: string }, Scope extends string>(
  server: Server,
  agent: string,
  scope: Scope,
): { http: true } | { http: false; name: string; scope: Scope } {
  if (transport(server) === "http") return { http: true };
  return { http: false, name: agent === "codex" ? codexKey(server.name) : server.name, scope };
}

/** Hands on a chosen file and clears the input, so the same file can be chosen again. */
export function takeChosenFile(
  input: { files: ArrayLike<File> | null; value: string },
  onFile: (file: File) => unknown,
): void {
  const file = input.files?.[0];
  if (file) void onFile(file);
  input.value = "";
}

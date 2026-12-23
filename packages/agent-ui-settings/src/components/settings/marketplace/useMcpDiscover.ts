import { useMemo, useState } from "react";
import type {
  ConfiguredMcpServerProjection,
  McpRegistryServer,
} from "@rightkit/agent-ui-core/lib/daemon/marketplaces";
import { type McpInstallAgent, type McpInstallScope, type McpInstallSelection, isInstalled } from "./mcpDiscover.js";

export interface McpDiscoverInput {
  projectCwd: string;
  query: string;
  results: McpRegistryServer[];
  popularResults: McpRegistryServer[];
  selectedServer: McpRegistryServer | null;
  installedServers: ConfiguredMcpServerProjection[];
  installAgent: McpInstallAgent;
  installScope: McpInstallScope;
  onSelect: (server: McpRegistryServer) => void;
  onInstall: (server: McpRegistryServer, selection: McpInstallSelection) => void | Promise<void>;
}

export function useMcpDiscover({
  projectCwd,
  query,
  results,
  popularResults,
  selectedServer,
  installedServers,
  installAgent,
  installScope,
  onSelect,
  onInstall,
}: McpDiscoverInput) {
  const [environment, setEnvironment] = useState<Record<string, string>>({});
  const [headers, setHeaders] = useState<Record<string, string>>({});
  const searchActive = query.trim().length >= 2;
  const displayResults = searchActive ? results : popularResults;
  const isServerInstalled = (server: McpRegistryServer) =>
    isInstalled(server, installedServers, installAgent);
  const selectedInstalled = selectedServer ? isServerInstalled(selectedServer) : false;
  const canUseProjectScope = Boolean(projectCwd) && installAgent !== "codex";
  const isScopeDisabled = (scope: McpInstallScope) =>
    (scope !== "user" && !canUseProjectScope) || (scope === "local" && installAgent === "codex");

  const selectedPackage = selectedServer?.packages[0];
  const selectedRemote = selectedServer?.remotes[0];
  const environmentVariables = useMemo(
    () => selectedPackage?.environmentVariables ?? [],
    [selectedPackage],
  );
  const headerDefinitions = useMemo(() => selectedRemote?.headers ?? [], [selectedRemote]);

  function selectServer(server: McpRegistryServer) {
    setEnvironment(
      Object.fromEntries((server.packages[0]?.environmentVariables ?? []).map((item) => [item.name, ""])),
    );
    setHeaders(
      Object.fromEntries((server.remotes[0]?.headers ?? []).map((item) => [item.name, item.value ?? ""])),
    );
    onSelect(server);
  }

  function install(server: McpRegistryServer) {
    onInstall(server, {
      agent: installAgent,
      scope: installScope,
      cwd: projectCwd || undefined,
      environment,
      headers,
    });
  }

  return {
    environment,
    setEnvironmentValue: (name: string, value: string) =>
      setEnvironment((current) => ({ ...current, [name]: value })),
    headers,
    setHeaderValue: (name: string, value: string) =>
      setHeaders((current) => ({ ...current, [name]: value })),
    searchActive,
    displayResults,
    isServerInstalled,
    selectedInstalled,
    isScopeDisabled,
    selectedPackage,
    selectedRemote,
    environmentVariables,
    headerDefinitions,
    selectServer,
    install,
  };
}

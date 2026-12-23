import { useEffect, useMemo } from "react";
import type { Command as ShellCommand } from "@rightkit/react-shell";
import { CommandPalette as ShellCommandPalette } from "@rightkit/react-shell/react";

import Icon from "./Icon.js";
import type { CommandInfo } from "../lib/daemon.js";
import type { RightPanelTab } from "../state/layoutStore.js";
import { orderPaletteItems, sessionPaletteItems, type SessionItem } from "./commandPaletteItems.js";
import {
  SCOPE_LABELS,
  usePaletteStore,
  type PaletteItem,
} from "../state/paletteStore.js";

type Pane = "session" | "tasks" | "runtime" | "terminal" | "memory";
export type UtilityTarget =
  | RightPanelTab
  | "terminal"
  | "maximize-utilities"
  | "maximize-terminal"
  | "reset-layout";

function buildPaneItems(
  onPane: (pane: Pane) => void,
  onOpenSettings: () => void,
  onOpenUtility: (tab: UtilityTarget) => void,
): PaletteItem[] {
  return [
    {
      key: "pane:session",
      label: "Go to Sessions",
      icon: "activity",
      scope: "global",
      group: "Views",
      kind: "view",
      type: "View",
      run: () => onPane("session"),
    },
    {
      key: "pane:settings",
      label: "Open Settings",
      icon: "settings",
      scope: "global",
      group: "Settings",
      kind: "setting",
      type: "View",
      run: () => onOpenSettings(),
    },
    {
      key: "pane:terminal",
      label: "Open Terminal Dock",
      icon: "terminal",
      scope: "global",
      group: "Views",
      kind: "view",
      type: "View",
      run: () => onOpenUtility("terminal"),
    },
    {
      key: "pane:runtime",
      label: "Go to Runtime",
      icon: "activity",
      scope: "global",
      group: "Views",
      kind: "view",
      type: "View",
      run: () => onPane("runtime"),
    },
    {
      key: "pane:memory",
      label: "Go to Memory",
      icon: "search",
      scope: "global",
      group: "Views",
      kind: "view",
      type: "View",
      run: () => onPane("memory"),
    },
    {
      key: "utility:files",
      label: "Open Files",
      icon: "folder",
      scope: "global",
      group: "Files",
      kind: "view",
      type: "View",
      run: () => onOpenUtility("files"),
    },
    {
      key: "utility:artifacts",
      label: "Open Artifacts",
      icon: "file",
      scope: "global",
      group: "Views",
      kind: "view",
      type: "View",
      run: () => onOpenUtility("artifacts"),
    },
    {
      key: "utility:review",
      label: "Open Review",
      icon: "diff",
      scope: "global",
      group: "Views",
      kind: "view",
      type: "View",
      run: () => onOpenUtility("review"),
    },
    {
      key: "utility:browser",
      label: "Open Browser",
      icon: "panel-right",
      scope: "global",
      group: "Views",
      kind: "view",
      type: "View",
      run: () => onOpenUtility("browser"),
    },
    {
      key: "utility:delivery",
      label: "Open Delivery",
      icon: "git",
      scope: "global",
      group: "Branches",
      kind: "view",
      type: "View",
      run: () => onOpenUtility("delivery"),
    },
    {
      key: "utility:environments",
      label: "Open Environments",
      icon: "server",
      scope: "global",
      group: "Views",
      kind: "view",
      type: "View",
      run: () => onOpenUtility("environments"),
    },
    {
      key: "utility:attention",
      label: "Open Attention",
      icon: "alert",
      scope: "global",
      group: "Views",
      kind: "view",
      type: "View",
      run: () => onOpenUtility("attention"),
    },
    {
      key: "utility:agents",
      label: "Open Agents",
      icon: "activity",
      scope: "global",
      group: "Views",
      kind: "view",
      type: "View",
      run: () => onOpenUtility("background-tasks"),
    },
    {
      key: "layout:maximize-utilities",
      label: "Maximize Workspace Utilities",
      icon: "maximize",
      scope: "global",
      group: "Views",
      kind: "view",
      type: "View",
      run: () => onOpenUtility("maximize-utilities"),
    },
    {
      key: "layout:maximize-terminal",
      label: "Maximize Terminal Dock",
      icon: "maximize",
      scope: "global",
      group: "Views",
      kind: "view",
      type: "View",
      run: () => onOpenUtility("maximize-terminal"),
    },
    {
      key: "layout:reset",
      label: "Reset Workspace Layout",
      icon: "panel",
      scope: "global",
      group: "Views",
      kind: "view",
      type: "View",
      run: () => onOpenUtility("reset-layout"),
    },
  ];
}

const PALETTE_LABELS = {
  placeholder: "Run a command or jump…",
  title: "Command palette",
  empty: "No matches",
  results: "Command palette results",
  inputAriaLabel: "Search commands, sessions, and views",
};

const keepStoreOrder = (commands: readonly ShellCommand[]) => commands;

export default function CommandPalette({
  open,
  onClose,
  commands,
  sessions,
  onPane,
  onRunCommand,
  onSelectSession,
  onOpenSettings,
  onOpenUtility = () => {},
  onSearchSessions,
  sessionSnippets,
  labels,
  paletteWidth = 560,
}: {
  open: boolean;
  onClose: () => void;
  commands: CommandInfo[];
  sessions: SessionItem[];
  onPane: (pane: Pane) => void;
  onRunCommand: (input: string) => void;
  onSelectSession: (id: string) => void;
  onOpenSettings: () => void;
  onOpenUtility?: (tab: UtilityTarget) => void;
  onSearchSessions?: (query: string) => void;
  sessionSnippets?: ReadonlyMap<string, string[]>;
  labels?: Partial<typeof PALETTE_LABELS>;
  paletteWidth?: number;
}) {
  const scope = usePaletteStore((state) => state.scope);
  const query = usePaletteStore((state) => state.query);
  const items = usePaletteStore((state) => state.items);
  const active = usePaletteStore((state) => state.active);
  const setQuery = usePaletteStore((state) => state.setQuery);
  const setActive = usePaletteStore((state) => state.setActive);
  const setSources = usePaletteStore((state) => state.setSources);

  const currentStore = usePaletteStore.getState();
  const renderedScope = currentStore.scope ?? scope;
  const renderedQuery = currentStore.query || query;
  const renderedItems = currentStore.items.length > 0 ? currentStore.items : items;
  const renderedActive = currentStore.active ?? active;

  const searching = renderedQuery.trim() !== "";
  const sessionItems: PaletteItem[] = useMemo(
    () =>
      sessionPaletteItems({
        sessions,
        searching,
        keyword: usePaletteStore.getState().query,
        sessionSnippets,
        onSelectSession,
        onPane,
      }),
    [searching, sessions, sessionSnippets, onSelectSession, onPane],
  );

  const paneItems = useMemo(
    () => buildPaneItems(onPane, onOpenSettings, onOpenUtility),
    [onPane, onOpenSettings, onOpenUtility],
  );

  useEffect(() => {
    setSources({
      commands,
      skills: [],
      panes: paneItems,
      sessions: sessionItems,
      onPane: (pane) => onPane(pane as Pane),
      onRunCommand,
      onSelectSession,
    });
  }, [commands, paneItems, sessionItems, onPane, onRunCommand, onSelectSession, setSources]);

  useEffect(() => {
    if (open) usePaletteStore.setState({ query: "", active: 0 });
  }, [open]);

  useEffect(() => {
    onSearchSessions?.(open ? query : "");
  }, [open, query, onSearchSessions]);

  const { groupOrder, visibleItems } = useMemo(
    () => orderPaletteItems(renderedItems, renderedQuery),
    [renderedItems, renderedQuery],
  );

  const shellCommands = useMemo<ShellCommand[]>(
    () =>
      visibleItems.map((item) => ({
        id: item.key,
        label: item.label,
        group: item.group,
        kind: item.type ?? item.kind,
        sublabel: item.sub,
        icon: <Icon name={item.icon} size={14} />,
        run: item.run,
      })),
    [visibleItems],
  );

  if (!open) return null;

  const activeItem = renderedItems[renderedActive];
  const activeVisible = Math.max(0, visibleItems.indexOf(activeItem));

  return (
    <ShellCommandPalette
      commands={shellCommands}
      onClose={onClose}
      rank={keepStoreOrder}
      limit={Number.MAX_SAFE_INTEGER}
      labels={{ ...PALETTE_LABELS, ...labels }}
      paletteWidth={paletteWidth}
      scopeLabel={SCOPE_LABELS[renderedScope]}
      groupOrder={groupOrder}
      query={renderedQuery}
      onQueryChange={setQuery}
      activeIndex={activeVisible}
      onActiveChange={(index) => {
        const next = visibleItems[index];
        if (next) setActive(Math.max(0, renderedItems.indexOf(next)));
      }}
      onRun={(command) => visibleItems.find((item) => item.key === command.id)?.run()}
    />
  );
}

import { useEffect, useMemo, type ReactNode } from "react";
import type { Command as ShellCommand } from "@rightkit/react-shell";
import { sessionPaletteItems, type SessionItem } from "../../components/commandPaletteItems.js";
import {
  SCOPE_LABELS,
  usePaletteOpenState,
  usePaletteStore,
  usePaletteView,
  type PaletteItem,
} from "../../state/paletteStore.js";
import type { CommandInfo } from "../../lib/daemon.js";

/** The palette lists commands in the order the store put them. */
export const keepStoreOrder = (commands: readonly ShellCommand[]) => commands;

/** The rows the shell palette draws, one per item, in the order given. */
export function paletteShellCommands(
  items: readonly PaletteItem[],
  renderIcon: (icon: PaletteItem["icon"]) => ReactNode,
): ShellCommand[] {
  return items.map((item) => ({
    id: item.key,
    label: item.label,
    group: item.group,
    kind: item.type ?? item.kind,
    sublabel: item.sub,
    icon: renderIcon(item.icon),
    run: item.run,
  }));
}

/** Runs the item behind the chosen row, and only that one. */
export function runPaletteItem(items: readonly PaletteItem[], id: string): void {
  items.find((item) => item.key === id)?.run();
}

export interface PaletteControllerOptions<Pane extends string> {
  open: boolean;
  commands: CommandInfo[];
  sessions: SessionItem[];
  sessionSnippets?: ReadonlyMap<string, string[]>;
  /** The host's own views and actions, memoised by the host. */
  panes: PaletteItem[];
  onSearchSessions?: (query: string) => void;
  onPane: (pane: Pane) => void;
  onRunCommand: (input: string) => void;
  onSelectSession: (id: string) => void;
  /** The host's glyph for an item. Pass a stable function. */
  renderIcon: (icon: PaletteItem["icon"]) => ReactNode;
}

/** What a command palette lists and does. Spread `paletteProps` onto the shell's palette. */
export function usePaletteController<Pane extends string>({
  open,
  commands,
  sessions,
  sessionSnippets,
  panes,
  onSearchSessions,
  onPane,
  onRunCommand,
  onSelectSession,
  renderIcon,
}: PaletteControllerOptions<Pane>) {
  const { scope, query, groupOrder, visibleItems, activeIndex, setActiveIndex } = usePaletteView();
  const setQuery = usePaletteStore((state) => state.setQuery);
  const setSources = usePaletteStore((state) => state.setSources);

  const searching = query.trim() !== "";
  const sessionItems: PaletteItem[] = useMemo(
    () =>
      sessionPaletteItems({
        sessions,
        searching,
        keyword: usePaletteStore.getState().query,
        sessionSnippets,
        onSelectSession,
        onPane: onPane as (pane: "session") => void,
      }),
    [searching, sessions, sessionSnippets, onSelectSession, onPane],
  );

  useEffect(() => {
    setSources({
      commands,
      skills: [],
      panes,
      sessions: sessionItems,
      onPane: (pane) => onPane(pane as Pane),
      onRunCommand,
      onSelectSession,
    });
  }, [commands, panes, sessionItems, onPane, onRunCommand, onSelectSession, setSources]);

  usePaletteOpenState(open, onSearchSessions);

  const shellCommands = useMemo(() => paletteShellCommands(visibleItems, renderIcon), [visibleItems, renderIcon]);

  return {
    paletteProps: {
      commands: shellCommands,
      rank: keepStoreOrder,
      limit: Number.MAX_SAFE_INTEGER,
      scopeLabel: SCOPE_LABELS[scope],
      groupOrder,
      query,
      onQueryChange: setQuery,
      activeIndex,
      onActiveChange: setActiveIndex,
      onRun: (command: { id: string }) => runPaletteItem(visibleItems, command.id),
    },
  };
}

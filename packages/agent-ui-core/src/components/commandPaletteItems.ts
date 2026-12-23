import type { PaletteGroup, PaletteItem, PaletteScope } from "../state/paletteStore.js";
import { sessionDisplayTitle } from "../lib/sessionTitle.js";
import { displayPath, projectName } from "../lib/utils.js";
import type { IconName } from "./Icon.js";

export type SessionItem = {
  id: string;
  title: string;
  preview?: string | null;
  model?: string;
  workspaceRoot?: string;
};

export const RECENT_SESSIONS = 8;

export const GROUP_ORDER: PaletteGroup[] = [
  "Recents",
  "Sessions",
  "Skills",
  "Plugins",
  "MCP",
  "Tools",
  "Commands",
  "Settings",
  "Files",
  "Branches",
  "Todos",
  "Views",
];

// Session rows for the palette: recent sessions while idle, every match while searching.
// `keyword` is the query that session snippet matches are keyed to.
export function sessionPaletteItems({
  sessions,
  searching,
  keyword,
  sessionSnippets,
  onSelectSession,
  onPane,
}: {
  sessions: SessionItem[];
  searching: boolean;
  keyword: string;
  sessionSnippets?: ReadonlyMap<string, string[]>;
  onSelectSession: (id: string) => void;
  onPane: (pane: "session") => void;
}): PaletteItem[] {
  return (searching ? sessions : sessions.slice(0, RECENT_SESSIONS)).map((s) => ({
    key: `session:${s.id}`,
    label: sessionDisplayTitle(s),
    sub: sessionSnippets?.get(s.id)?.[0] ?? projectName(displayPath(s.workspaceRoot ?? "")),
    keywords: sessionSnippets?.has(s.id) ? [keyword] : undefined,
    icon: "code" as IconName,
    scope: "global" as PaletteScope,
    group: "Sessions" as PaletteGroup,
    kind: "session" as const,
    type: "Session" as const,
    run: () => {
      onSelectSession(s.id);
      onPane("session");
    },
  }));
}

// Group order for the visible list: the fixed order when idle, first-seen order while searching.
export function orderPaletteItems(
  items: PaletteItem[],
  query: string,
): { groupOrder: PaletteGroup[]; visibleItems: PaletteItem[] } {
  const groupOrder: PaletteGroup[] = query.trim()
    ? [...new Set(items.map((item) => item.group))]
    : GROUP_ORDER;
  const byGroup = new Map<PaletteGroup, PaletteItem[]>();
  for (const item of items) {
    const rows = byGroup.get(item.group);
    if (rows) rows.push(item);
    else byGroup.set(item.group, [item]);
  }
  const visibleItems = [...byGroup.entries()]
    .sort((a, b) => groupOrder.indexOf(a[0]) - groupOrder.indexOf(b[0]))
    .flatMap(([, rows]) => rows);
  return { groupOrder, visibleItems };
}

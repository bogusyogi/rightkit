// A list of conversations: the state of each row, what the user marked on it (pinned, archived, renamed, folded), and the
// list as sorted, filtered and grouped. The rows' further fields, the markup and every word are the host's.
import { useState } from "react";
import { usePersistedState } from "./react/hooks.js";

export type RowState = "needs" | "working" | "done" | "idle";
export type ListSort = "recent" | "status" | "name" | "project";
export type ListShow = "all" | RowState | "archived";

export interface ListRow {
  id: string;
  name: string;
  project?: string;
  activity: RowState;
  /** Minutes since it last changed. */
  ageMin: number;
  /** The row this one hangs under. */
  parent?: string;
}

export interface RowFlags {
  pinned?: boolean;
  archived?: boolean;
  /** The finished work was looked at, so the row reads as idle. */
  seen?: boolean;
  muted?: boolean;
  paused?: boolean;
  /** The name the user gave it. */
  name?: string;
  folded?: boolean;
}

export interface ListView {
  sort: ListSort;
  show: ListShow;
  collapsed: boolean;
}

export const DEFAULT_LIST_VIEW: ListView = { sort: "recent", show: "all", collapsed: false };
const STATE_ORDER: readonly RowState[] = ["needs", "working", "done", "idle"];
export const LIST_SHOWS: readonly ListShow[] = ["all", ...STATE_ORDER, "archived"];

type Flags = Readonly<Record<string, RowFlags>>;

const rowState = (row: ListRow, flags: Flags): RowState => (row.activity === "done" && flags[row.id]?.seen ? "idle" : row.activity);

export interface ShownRow<R extends ListRow> {
  row: R;
  state: RowState;
}

export type ListItem<R extends ListRow> =
  /** `kids` are the rows to draw under it, none while folded; `kidCount` counts them either way. A folded row shows that a kid needs the user. */
  | (ShownRow<R> & { kind: "row"; kids: ShownRow<R>[]; kidCount: number; folded: boolean })
  | { kind: "rule" }
  | { kind: "group"; label: string };

/** The rows to draw, pinned ones first, with a rule after them and a heading for each group of the sort. */
export function arrangeList<R extends ListRow>(rows: readonly R[], flags: Flags, view: ListView, stateLabel: (state: RowState) => string): ListItem<R>[] {
  const name = (r: R) => flags[r.id]?.name ?? r.name;
  const matches = (r: R) => {
    const archived = flags[r.id]?.archived === true;
    if (view.show === "archived") return archived;
    return !archived && (view.show === "all" || rowState(r, flags) === view.show);
  };
  const kidsOf = (r: R) => rows.filter((k) => k.parent === r.id);
  const ids = new Set(rows.map((r) => r.id));
  // A row whose parent is gone stands on its own.
  const visible = rows.filter((r) => (!r.parent || !ids.has(r.parent)) && (matches(r) || kidsOf(r).some(matches)));
  const rank = (r: R) => STATE_ORDER.indexOf(rowState(r, flags));
  const compare = (a: R, b: R): number => {
    switch (view.sort) {
      case "status": return rank(a) - rank(b) || a.ageMin - b.ageMin;
      case "name": return name(a).localeCompare(name(b));
      case "project": return (a.project ?? "").localeCompare(b.project ?? "") || a.ageMin - b.ageMin;
      default: return a.ageMin - b.ageMin;
    }
  };
  const item = (row: R): ListItem<R> => {
    const kids = kidsOf(row).filter(matches).map((k) => ({ row: k, state: rowState(k, flags) }));
    const folded = flags[row.id]?.folded === true;
    const needs = folded && kids.some((k) => k.state === "needs");
    return { kind: "row", row, state: needs ? "needs" : rowState(row, flags), kids: folded ? [] : kids, kidCount: kids.length, folded };
  };
  const pinned = visible.filter((r) => flags[r.id]?.pinned).sort(compare);
  const rest = visible.filter((r) => !flags[r.id]?.pinned).sort(compare);
  const out = pinned.map(item);
  if (pinned.length && rest.length) out.push({ kind: "rule" });
  let last = "";
  for (const row of rest) {
    const group = view.sort === "status" ? stateLabel(rowState(row, flags)) : view.sort === "project" ? row.project ?? "" : "";
    if (group && group !== last) {
      out.push({ kind: "group", label: group });
      last = group;
    }
    out.push(item(row));
  }
  return out;
}

export function needsYouCount(rows: readonly ListRow[], flags: Flags): number {
  return rows.filter((r) => !flags[r.id]?.archived && rowState(r, flags) === "needs").length;
}

/** The rows, the marks on them (kept under `flagsKey`), and the row that is selected or being renamed. */
export function useConversationList<R extends ListRow>(flagsKey: string) {
  const [rows, setRows] = useState<readonly R[]>([]);
  const [flags, setFlags] = usePersistedState<Record<string, RowFlags>>(flagsKey, {});
  const [selected, setSelected] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const setFlag = (id: string, patch: RowFlags) => setFlags((all) => ({ ...all, [id]: { ...all[id], ...patch } }));
  return {
    rows,
    /** Puts the host's rows in place; the list starts empty. */
    setRows,
    flags,
    selected,
    renaming,
    setFlag,
    /** Turns a mark on, or off again. */
    toggle: (id: string, flag: Exclude<keyof RowFlags, "name">) => setFlags((all) => ({ ...all, [id]: { ...all[id], [flag]: !all[id]?.[flag] } })),
    nameOf: (row: R): string => flags[row.id]?.name ?? row.name,
    startRename: setRenaming,
    cancelRename: () => setRenaming(null),
    /** Keeps the new name; an empty one changes nothing. */
    rename: (id: string, typed: string) => {
      const name = typed.trim();
      if (name) setFlag(id, { name });
      setRenaming(null);
    },
    open: (row: R) => {
      setSelected(row.id);
      if (row.activity === "done") setFlag(row.id, { seen: true });
    },
    remove: (id: string) => setRows((all) => all.filter((r) => r.id !== id)),
    fork: (row: R, name: string) => setRows((all) => {
      // Marks outlive a removed row, so its id is not taken again.
      let n = 1;
      const id = () => `${row.id}-fork-${n}`;
      while (flags[id()] || all.some((r) => r.id === id())) n += 1;
      return [...all, { ...row, id: id(), name, activity: "idle", ageMin: 0 }];
    }),
  };
}

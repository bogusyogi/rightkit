// Rows the user puts in order: the up and down buttons, and a group of switches that keeps at least one on.
import type { ReactNode } from "react";
import { IconButton, Toggle } from "@rightkit/react-shell/react";
import { SettingRow, SettingsGroup } from "./primitives.js";

/** `ids` with `id` swapped `by` places; null when that would leave the list. */
export function movedId(ids: readonly string[], id: string, by: number): string[] | null {
  const next = [...ids];
  const i = next.indexOf(id);
  const j = i + by;
  if (i < 0 || j < 0 || j >= next.length) return null;
  [next[i], next[j]] = [next[j], next[i]];
  return next;
}

export interface OrderLabels {
  ariaMoveUp: (name: string) => string;
  titleMoveUp: string;
  ariaMoveDown: (name: string) => string;
  titleMoveDown: string;
}

export function OrderButtons({ name, first, last, onMove, up, down, labels, className }: {
  name: string;
  first: boolean;
  last: boolean;
  onMove: (by: number) => void;
  up: ReactNode;
  down: ReactNode;
  labels: OrderLabels;
  className?: string;
}) {
  return (
    <span className={className}>
      <IconButton disabled={first} onClick={() => onMove(-1)} label={labels.ariaMoveUp(name)} title={labels.titleMoveUp}>{up}</IconButton>
      <IconButton disabled={last} onClick={() => onMove(1)} label={labels.ariaMoveDown(name)} title={labels.titleMoveDown}>{down}</IconButton>
    </span>
  );
}

export interface OrderedSwitch {
  id: string;
  name: string;
  glyph: string;
  connected: boolean;
  order: number;
}

export function OrderedSwitchGroup({ items, title, describe, icon, onOrder, onToggle, up, down, labels, classNames: c = {} }: {
  items: OrderedSwitch[];
  title: string;
  describe: (item: OrderedSwitch) => string;
  icon: (item: OrderedSwitch) => ReactNode;
  onOrder: (ids: string[]) => void;
  onToggle: (id: string, on: boolean) => void;
  up: ReactNode;
  down: ReactNode;
  labels: OrderLabels & { showToggleLabel: (name: string) => string; noteAtLeastOneGauge: string };
  classNames?: { group?: string; rows?: string; row?: string; order?: string; note?: string };
}) {
  const rows = [...items].sort((a, b) => a.order - b.order);
  const on = rows.filter((g) => g.connected).length;
  const move = (id: string, by: number) => {
    const next = movedId(rows.map((g) => g.id), id, by);
    if (next) onOrder(next);
  };
  return (
    <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={title}>
      {rows.map((g, i) => (
        <SettingRow className={c.row} key={g.id} label={g.name} description={describe(g)}>
          {icon(g)}
          <OrderButtons className={c.order} name={g.name} first={i === 0} last={i === rows.length - 1} onMove={(by) => move(g.id, by)} up={up} down={down} labels={labels} />
          <Toggle checked={g.connected} disabled={g.connected && on <= 1} onChange={(v) => onToggle(g.id, v)} label={labels.showToggleLabel(g.name)} />
        </SettingRow>
      ))}
      <div className={c.note}>{labels.noteAtLeastOneGauge}</div>
    </SettingsGroup>
  );
}

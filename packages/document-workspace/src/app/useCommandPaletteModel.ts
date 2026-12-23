import { useCallback, useMemo, useRef } from "react";
import { rankItems as rankByScore } from "@rightkit/platform-ui/headless";
import type { Command } from "@rightkit/react-shell/react";
import type { PaletteItem } from "./paletteItem.js";

/** The palette's commands and ranking, from the host's palette rows and section order. */
export function useCommandPaletteModel(items: PaletteItem[], groupOrder: readonly string[]) {
  // A command runs once per open palette: a second Enter or click during the exit animation is dropped.
  const ran = useRef(false);
  const commands = useMemo<Command[]>(
    () =>
      items.map((it) => ({
        id: it.id,
        label: it.label,
        hint: it.hint,
        icon: it.icon,
        group: it.group,
        run: () => {
          if (ran.current) return;
          ran.current = true;
          it.run();
        },
      })),
    [items],
  );

  // Keeps the ranking: subsequence score within each section, sections in the host's order. The
  // shell groups by first-seen order, so the first section must come first here.
  const rank = useCallback(
    (all: readonly Command[], query: string, limit: number): Command[] => {
      const ranked = rankByScore(all, query);
      return groupOrder.flatMap((group) => ranked.filter((c) => c.group === group)).slice(0, limit);
    },
    [groupOrder],
  );

  return { commands, rank };
}

import { useEffect, useId, useRef, useState } from "react";
import { accountGeneration, activeRows, rosterRows, type GlimpseRow, type GlimpseSource } from "../usageGlimpse.js";

export interface UsageGlimpseWords {
  title: string;
  allAccounts: string;
  unknown: string;
  failed: string;
  loading: string;
  fiveHour: string;
  weekly: string;
  minutesAgo: (minutes: number) => string;
}

export interface UsageGlimpseProps {
  /** The usage snapshot the host already holds; null or missing until it has one. */
  accounts: readonly GlimpseSource[] | null | undefined;
  words: UsageGlimpseWords;
  /** A fuller list of logins, read only while the list is open. Without it the list comes from `accounts`. */
  readRoster?: () => Promise<readonly GlimpseSource[]>;
}

/** The fuller list, only while open. An answer asked for under another account generation is never shown. */
function useRoster(open: boolean, generation: string, read: UsageGlimpseProps["readRoster"]) {
  const [answer, setAnswer] = useState<{ generation: string; sources: readonly GlimpseSource[] | null } | null>(null);
  const latest = useRef(read);
  latest.current = read;
  useEffect(() => {
    if (!open || !latest.current) return;
    let alive = true;
    const keep = (sources: readonly GlimpseSource[] | null) => {
      if (alive) setAnswer({ generation, sources });
    };
    latest.current().then(keep, () => keep(null));
    return () => {
      alive = false;
      setAnswer(null);
    };
  }, [open, generation]);
  return answer?.generation === generation ? answer : null;
}

/** Usage of the logins in use, with a button that opens every saved login. It fetches and polls nothing itself. */
export function UsageGlimpse({ accounts, words, readRoster }: UsageGlimpseProps) {
  const [open, setOpen] = useState(false);
  const list = useId();
  const answer = useRoster(open, accountGeneration(accounts ?? []), readRoster);
  if (!accounts?.length) return null;
  const now = Date.now();
  const roster = !open ? null : !readRoster ? accounts : answer && (answer.sources ?? accounts);
  const rows = open ? (roster ? rosterRows(roster, words, now) : null) : activeRows(accounts, words, now);

  const row = (item: GlimpseRow) => (
    <li key={item.key} className="rk-usage-row">
      <span className="rk-usage-name">{item.name}</span>
      {item.windows.length === 0 ? (
        <span className="rk-usage-unknown">{words.unknown}</span>
      ) : (
        item.windows.map((w) => (
          <span key={w.label} className={w.percent == null ? "rk-usage-unknown" : "rk-usage-value"}>
            {`${w.label} ${w.percent == null ? words.unknown : `${w.percent}%`}`}
          </span>
        ))
      )}
      {item.oldMinutes != null && <span className="rk-usage-age">{words.minutesAgo(item.oldMinutes)}</span>}
      {item.failed && <span className="rk-usage-failed">{words.failed}</span>}
    </li>
  );

  return (
    <section
      className="rk-usage"
      aria-label={words.title}
      onKeyDown={(event) => {
        if (event.key === "Escape" && open) {
          event.stopPropagation();
          setOpen(false);
        }
      }}
    >
      <button type="button" className="rk-usage-toggle" aria-expanded={open} aria-controls={list} onClick={() => setOpen(!open)}>
        <span>{words.title}</span>
        <span className="rk-usage-more">{words.allAccounts}</span>
      </button>
      <ul id={list} className={open ? "rk-usage-list rk-usage-roster" : "rk-usage-list"} aria-busy={rows == null}>
        {rows == null ? <li className="rk-usage-row">{words.loading}</li> : rows.map(row)}
      </ul>
    </section>
  );
}

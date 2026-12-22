// Label as and Move to for a list selection. A label has its own id in each account, so across
// accounts only the labels every selected account has (by name) are offered.
import { useEffect, useState } from "react";
import { useAppStore } from "../store/index.js";
import { listLabels, type LabelRow, type ThreadRef } from "../lib/ipc.js";
import { userLabelsOf } from "../lib/mail.js";
import { mailLabels } from "../lib/host.js";

/** Why a picked snooze time cannot be used. */
export function snoozeProblem(problem: "missing" | "invalid" | "past"): string {
  if (problem === "missing") return mailLabels().snoozeNeedsTime;
  return problem === "invalid" ? mailLabels().snoozeInvalidTime : mailLabels().snoozeNeedsFutureTime;
}

export function useBulkLabels(refs: ThreadRef[]) {
  const runRelabel = useAppStore((s) => s.runRelabel);
  const setErr = useAppStore((s) => s.setErr);
  const labels = useAppStore((s) => s.labels);
  const accounts = [...new Set(refs.map((r) => r.account_id))].sort();
  const key = accounts.join("\n");
  const [loaded, setLoaded] = useState<{ key: string; lists: LabelRow[][] }>({ key: "", lists: [] });

  useEffect(() => {
    if (!key) return;
    let live = true;
    Promise.all(key.split("\n").map((account) => listLabels(account)))
      .then((lists) => {
        if (live) setLoaded({ key, lists: lists.map(userLabelsOf) });
      })
      .catch((e) => setErr(String(e)));
    return () => {
      live = false;
    };
  }, [key, labels, setErr]);

  const [first = [], ...rest] = loaded.key === key ? loaded.lists : [];
  return first.flatMap((label) => {
    const ids = [label.id];
    for (const list of rest) {
      const match = list.find((l) => l.name === label.name);
      if (!match) return [];
      ids.push(match.id);
    }
    const groups = (remove: string[]) =>
      accounts.map((account, i) => ({
        refs: refs.filter((r) => r.account_id === account),
        add: [ids[i]],
        remove,
      }));
    return [
      {
        id: label.id,
        name: label.name,
        apply: () => runRelabel("label", groups([])),
        move: () => runRelabel("move", groups(["INBOX"])),
      },
    ];
  });
}

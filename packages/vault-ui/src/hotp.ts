/**
 * The next HOTP code (RFC 4226) of one item. Each `next` uses one code and the engine saves the counter, so the item's
 * revision changes and the host is told. A made code is shown only while the item has not moved past that revision.
 */
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { errorText } from "./engine.js";
import { explainRefusal, runAction, type HotpCode, type RecordClient, type RefusalWords, type ViewGuard } from "./records.js";
import { createStore } from "./requestQueue.js";
import { visibleHotp } from "./totp.js";

export interface HotpWords {
  /** Said after a code was copied. */
  copied: string;
  refusals: RefusalWords;
}

export interface HotpSources {
  records: Pick<RecordClient, "hotp">;
  guard: ViewGuard;
  copySecret: (value: string) => Promise<void>;
  onChanged: () => void;
  words: HotpWords;
}

export function createHotp({ records, guard, copySecret, onChanged, words }: HotpSources) {
  const store = createStore<{ made: HotpCode | undefined; note: string }>({ made: undefined, note: "" });
  const setNote = (note: string) => store.set({ note });
  const explain = (e: unknown) => explainRefusal(e, words.refusals, errorText);
  return {
    getState: store.get,
    subscribe: store.subscribe,
    next: (id: string, revision: number) => runAction(guard, async () => {
      const made = await records.hotp(id, revision);
      store.set({ made });
      onChanged();
      return undefined;
    }, setNote, explain),
    copy: (code: string) => runAction(guard, async () => {
      await copySecret(code);
      return words.copied;
    }, setNote, explain),
  };
}

/** `createHotp` for a React view of one item. Sources other than `onChanged` are read once. */
export function useHotp(sources: HotpSources, item: { id: string; revision: number }) {
  const changed = useRef(sources.onChanged);
  useEffect(() => {
    changed.current = sources.onChanged;
  }, [sources.onChanged]);
  const [hotp] = useState(() => createHotp({ ...sources, onChanged: () => changed.current() }));
  const { made, note } = useSyncExternalStore(hotp.subscribe, hotp.getState);
  const shown = visibleHotp(made, item.revision);
  return {
    shown,
    note,
    next: () => hotp.next(item.id, item.revision),
    copy: () => { if (shown) hotp.copy(shown.code); },
  };
}

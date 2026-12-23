// The messages waiting out their Undo time. Each has its own deadline: a second Send, or a quit, never shortens it.
// No React and no engine, so the rule can be tested by itself.

export interface HeldSend<T> {
  item: T;
  /** When it goes (epoch ms); null while it waits for `hold` again, as after a refusal by the app lock. */
  until: number | null;
}

export interface HeldSendsDeps<T> {
  /** The message's own number. */
  idOf: (item: T) => number;
  /** The Undo time is over: send it. The message is no longer held. */
  fire: (item: T) => void;
  /** The held messages changed; oldest first. */
  onChange: (items: T[]) => void;
}

export function createHeldSends<T>({ idOf, fire, onChange }: HeldSendsDeps<T>) {
  let held: Array<HeldSend<T> & { timer?: ReturnType<typeof setTimeout> }> = [];
  const waiters: Array<() => void> = [];
  const known = new Set<number>();
  let quitting = false;

  function set(next: typeof held): void {
    held = next;
    onChange(held.map((h) => h.item));
    for (const done of waiters.splice(0)) done();
  }

  /** Take one back without sending it; the newest when no `id` is given. */
  function take(id?: number): T | null {
    const found = id === undefined ? held.at(-1) : held.find((h) => idOf(h.item) === id);
    if (!found) return null;
    clearTimeout(found.timer);
    set(held.filter((h) => h !== found));
    return found.item;
  }

  /** Hold `item` until its deadline, or with null until it is held again. Keeps its place in the list. */
  function hold(item: T, until: number | null): void {
    const id = idOf(item);
    known.add(id);
    const entry: (typeof held)[number] = { item, until };
    if (until !== null && !quitting) {
      entry.timer = setTimeout(() => {
        set(held.filter((h) => h !== entry));
        fire(item);
      }, Math.max(0, until - Date.now()));
    }
    const before = held.find((h) => idOf(h.item) === id);
    clearTimeout(before?.timer);
    set(before ? held.map((h) => (h === before ? entry : h)) : [...held, entry]);
  }

  /** For a quit. Resolves when none is due within `waitMs` from now any more. Nothing is sent early. What is due
   *  later stays held and no longer goes in this run, or the quit would cut off a send that has just begun. */
  async function settle(waitMs: number): Promise<void> {
    const limit = Date.now() + waitMs;
    while (held.some((h) => h.until !== null && h.until <= limit)) {
      await new Promise<void>((resolve) => waiters.push(resolve));
    }
    quitting = true;
    for (const h of held) clearTimeout(h.timer);
  }

  return {
    hold,
    take,
    settle,
    /** Those without a deadline, as after a refusal by the app lock. */
    waiting: () => held.filter((h) => h.until === null).map((h) => h.item),
    /** True once a message was held in this run, whatever became of it since. */
    known: (id: number) => known.has(id),
  };
}

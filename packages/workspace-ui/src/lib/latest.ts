// Which load is the newest. A response that a later call overtook must not touch the data or the busy flag.

export interface Latest {
  /** Starts a load. The result says whether no later one has started since. */
  take(): () => boolean;
  /** The same answer for the load already started, without starting another. */
  current(): () => boolean;
  /** True when `account` differs from the one last seen, so the data held belongs to another account. */
  switched(account: string | null): boolean;
  /** Repeats the newest load in its newest scope; a change calls this once it has landed. */
  again?: () => Promise<void> | void;
  /** Marks the load just taken as unanswered until `request` settles; hands the request back. */
  wait<T>(request: Promise<T>): Promise<T>;
  /**
   * For a local edit: supersedes an unanswered load, which may predate the edit. Call the result once the change has
   * settled. While any edit is pending no load is applied; the last one to settle runs `again` if a load was
   * superseded or has started meanwhile. An edit made under another `account` than the one last seen does nothing.
   */
  edit(account?: string): () => void;
}
export function createLatest(): Latest {
  let count = 0;
  let seen: string | null | undefined;
  let waiting = -1;
  let epoch = 0;
  let pending = 0;
  let stale = false;
  let duringEdit = false;
  const current = () => {
    const mine = count;
    const usable = !duringEdit;
    return () => usable && mine === count;
  };
  const latest: Latest = {
    take: () => {
      count++;
      duringEdit = pending > 0;
      if (duringEdit) stale = true;
      return current();
    },
    current,
    switched: (account) => {
      const was = seen;
      seen = account;
      if (was === undefined || was === account) return false;
      epoch++;
      pending = 0;
      stale = false;
      duringEdit = false;
      return true;
    },
    wait: (request) => {
      const mine = (waiting = count);
      return request.finally(() => {
        if (waiting === mine) waiting = -1;
      });
    },
    edit: (account) => {
      if (account !== undefined && seen !== undefined && account !== seen) return () => {};
      if (waiting === count) {
        count++;
        stale = true;
      }
      pending++;
      const mine = epoch;
      return () => {
        if (mine !== epoch || --pending > 0 || !stale) return;
        stale = false;
        void latest.again?.();
      };
    },
  };
  return latest;
}

const shared = new WeakMap<object, Map<string, Latest>>();

/**
 * The counter `name` of one host store, so every model that writes the same field agrees on the newest load,
 * including across unmounts. `store` is the host's `useState`, which must keep its identity.
 */
export function latestFor(store: object, name: string): Latest {
  let named = shared.get(store);
  if (!named) shared.set(store, (named = new Map()));
  let latest = named.get(name);
  if (!latest) named.set(name, (latest = createLatest()));
  return latest;
}

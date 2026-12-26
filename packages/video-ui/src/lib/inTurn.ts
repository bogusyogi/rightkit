const tails = new Map<string, Promise<unknown>>();

/** Runs `call` when the one made before it for `key` has settled, however long that takes. */
export function inTurn<T>(key: string, call: () => Promise<T>): Promise<T> {
  const run = (tails.get(key) ?? Promise.resolve()).then(call);
  const tail = run.then(() => undefined, () => undefined);
  tails.set(key, tail);
  void tail.then(() => {
    if (tails.get(key) === tail) tails.delete(key);
  });
  return run;
}

/**
 * A queue for native calls whose order matters: each starts when the one made before it has
 * settled, and a failed call does not stop the next.
 */
export function orderedQueue() {
  let tail: Promise<unknown> = Promise.resolve();
  return <T>(call: () => Promise<T>): Promise<T> => {
    const run = tail.then(() => call());
    tail = run.catch(() => undefined);
    return run;
  };
}

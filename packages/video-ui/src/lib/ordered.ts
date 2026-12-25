/**
 * A queue for native calls whose order matters: each starts when the one made before it has
 * settled, and a failed call does not stop the next. A call that has not answered after
 * `limitMs` counts as failed, so it cannot hold the queue for good; `late` runs if it answers
 * after all.
 */
export function orderedQueue(limitMs = 30_000) {
  let tail: Promise<unknown> = Promise.resolve();
  return <T>(call: () => Promise<T>, late?: () => void): Promise<T> => {
    const run = tail.then(() => within(call(), limitMs, late));
    tail = run.catch(() => undefined);
    return run;
  };
}

function within<T>(call: Promise<T>, ms: number, late?: () => void): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const limit = new Promise<never>((_, reject) => {
    timer = setTimeout(() => {
      reject(new Error(`no answer after ${ms} ms`));
      if (late) void call.then(late, () => undefined);
    }, ms);
  });
  return Promise.race([call, limit]).finally(() => clearTimeout(timer));
}

/** Latest reply wins: each run takes a ticket, and a reply that is no longer the newest ticket is dropped. */
export function createLatest() {
  let ticket = 0;
  return {
    /**
     * Runs `work`, at once or after `delayMs`, and hands its answer to `accept` only if no later run started. `work` can
     * ask `current` before acting on a failure. Returns a cancel for a run still waiting on its delay.
     */
    run<T>(work: (current: () => boolean) => Promise<T | undefined>, accept: (value: T) => void, delayMs?: number): () => void {
      const mine = ++ticket;
      const current = () => mine === ticket;
      const go = async () => {
        const found = await work(current);
        if (current() && found !== undefined) accept(found);
      };
      if (delayMs === undefined) {
        void go();
        return () => undefined;
      }
      const timer = setTimeout(() => void go(), delayMs);
      return () => clearTimeout(timer);
    },
  };
}

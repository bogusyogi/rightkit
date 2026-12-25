/** A delayed search for suggestions. Only the newest one answers, and none does after `cancel`: a late reply
 *  must not open again a list the user has closed. */
export function createSuggestionSearch<T>(delayMs: number) {
  let turn = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  function cancel(): void {
    turn += 1;
    clearTimeout(timer);
  }
  return {
    /** `show` gets null when the search fails. */
    start(search: () => Promise<T>, show: (found: T | null) => void): void {
      cancel();
      const mine = turn;
      const answer = (found: T | null) => { if (mine === turn) show(found); };
      timer = setTimeout(() => { search().then(answer, () => answer(null)); }, delayMs);
    },
    cancel,
  };
}

export interface VisibleSearchThread {
  account_id?: string;
  thread_id?: string;
  from_name?: string;
  subject?: string;
  snippet?: string;
  participants?: string[];
}

/** Words before a colon that are text, as `is_text_prefix` in `rightkit-mail` reads them; a word of digits is text too. */
export const SEARCH_TEXT_PREFIXES: readonly string[] = ["re", "fw", "fwd"];

/** An `in:`, `from:` and the like, known or not: meaning search does not read operators. `10:30` and `Re:invoice` are text. */
export function hasSearchOperator(query: string): boolean {
  const isText = (word: string) => /^\d+$/.test(word) || SEARCH_TEXT_PREFIXES.includes(word.toLowerCase());
  // The first word decides; before a quoted phrase the parser reads every word of the chain (`Re:Fwd:"x"`).
  return [...query.matchAll(/(?:^|\s)[-({]*((?:[a-z0-9_]+:)+)("?)/gi)].some(([, chain, quote]) => {
    const words = chain.slice(0, -1).split(":");
    return !(quote ? words.every(isText) : isText(words[0]));
  });
}

export function searchAccountId(
  folder: string,
  activeAccount: string | null,
  activeLabel: string | null,
): string | null {
  if (activeLabel) return activeAccount;
  return folder === "all" ? null : activeAccount;
}

export function visibleThreadMatches<T extends VisibleSearchThread>(
  threads: T[],
  query: string,
): T[] {
  const q = query.trim().toLocaleLowerCase();
  if (!q) return [];
  return threads.filter((thread) => {
    const haystack = [
      thread.from_name,
      thread.subject,
      thread.snippet,
      ...(thread.participants ?? []),
    ]
      .filter(Boolean)
      .join(" ")
      .toLocaleLowerCase();
    return haystack.includes(q);
  });
}

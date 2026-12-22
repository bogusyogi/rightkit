// Match computation for the in-frame find engines (interactive HTML bridge and MDX runtime). Both run
// inside a sandboxed iframe under the preview CSP with no imports, so the engine is kept as a plain JS
// SOURCE STRING that each bridge script inlines; the host-side test evaluates the very same text.
// Keep it self-contained ES2018 (no TS, no outside references). `\` below is a single backslash in the
// emitted source, and the text must not be passed through a `$`-sensitive String.replace replacement.

/** Cap on matches one find pass reports/wraps, so a pattern like `\w` can't wrap a whole large page. */
export const FIND_MAX_MATCHES = 10000;
/** Wall-clock budget (ms) for the regex scan loop. */
export const FIND_REGEX_BUDGET_MS = 500;

export const FIND_COMPUTE_SOURCE = String.raw`function vrFindCompute(text, q, opts) {
  var out = [];
  if (!q) return { matches: out, invalid: false };
  var MAX = ${FIND_MAX_MATCHES};
  var matchCase = !!opts.matchCase;
  var wholeWord = !!opts.wholeWord;
  var wordChar = function (ch) { return ch != null && /[\p{L}\p{N}_]/u.test(ch); };
  if (opts.regex) {
    var re;
    try {
      var flags = matchCase ? "gu" : "giu";
      new RegExp(q, flags); // validate the user pattern alone so wrapping can't re-balance a stray ")"
      // Lookarounds, not \b: the literal path is Unicode word-aware and the two must agree.
      var edge = "[\\p{L}\\p{N}_]";
      re = new RegExp(wholeWord ? "(?<!" + edge + ")(?:" + q + ")(?!" + edge + ")" : q, flags);
    } catch (_) {
      return { matches: out, invalid: true };
    }
    var deadline = Date.now() + ${FIND_REGEX_BUDGET_MS};
    var m;
    while ((m = re.exec(text)) !== null) {
      if (m[0].length === 0) { re.lastIndex += 1; continue; }
      out.push({ start: m.index, end: m.index + m[0].length });
      if (out.length >= MAX || Date.now() > deadline) break;
    }
    return { matches: out, invalid: false };
  }
  // Folding must keep every character's length: a lowercase that changes length (U+0130) would shift offsets.
  var fold = function (s) {
    var lo = s.toLowerCase();
    if (lo.length === s.length) return lo;
    var parts = "";
    for (var ch of s) { var l = ch.toLowerCase(); parts += l.length === ch.length ? l : ch; }
    return parts;
  };
  var hay = matchCase ? text : fold(text);
  var needle = matchCase ? q : fold(q);
  var i = hay.indexOf(needle);
  while (i !== -1) {
    var s = i, e = i + needle.length;
    if (!wholeWord || (!wordChar(text[s - 1]) && !wordChar(text[e]))) out.push({ start: s, end: e });
    if (out.length >= MAX) break;
    i = hay.indexOf(needle, i + (needle.length || 1));
  }
  return { matches: out, invalid: false };
}`;

export interface FindComputeOptions {
  matchCase?: boolean;
  wholeWord?: boolean;
  regex?: boolean;
}

export interface FindComputeResult {
  matches: Array<{ start: number; end: number }>;
  invalid: boolean;
}

/** Host-side handle on the exact function the bridges inline (used by tests). */
export function computeFindMatches(
  text: string,
  query: string,
  options: FindComputeOptions,
): FindComputeResult {
  return new Function(`${FIND_COMPUTE_SOURCE}; return vrFindCompute;`)()(text, query, options);
}

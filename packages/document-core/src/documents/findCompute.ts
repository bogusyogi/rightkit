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
      if (hasRunawayRepeat(q)) return { matches: out, invalid: true };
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
    for (var ch of s) { var l = ch === "\u0130" ? "i" : ch.toLowerCase(); parts += l.length === ch.length ? l : ch; }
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
}
function hasRunawayRepeat(source) {
  var pos = 0;
  var repeated = [];
  function readQuantifier() {
    var ch = source.charAt(pos);
    var q = null;
    var len = 0;
    if (ch === "*" || ch === "+" || ch === "?") {
      q = { min: ch === "+" ? 1 : 0, max: ch === "?" ? 1 : Infinity };
      len = 1;
    } else if (ch === "{") {
      var m = /^\{(\d+)(,(\d*))?\}/.exec(source.slice(pos));
      if (m) {
        var min = Number(m[1]);
        q = { min: min, max: m[2] === undefined ? min : m[3] === "" ? Infinity : Number(m[3]) };
        len = m[0].length;
      }
    }
    if (!q) return null;
    pos += len;
    if (source.charAt(pos) === "?") pos += 1; // lazy suffix: same repeat behaviour
    return q;
  }
  function parseAtom() {
    var ch = source.charAt(pos);
    var atom = { group: null, quant: null };
    if (ch === "\\") {
      pos += /^\\(?:[pPu]\{[^}]*\}|u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2}|k<[^>]*>|c[a-zA-Z]|[\s\S])/.exec(source.slice(pos))[0].length;
    } else if (ch === "[") {
      pos += 1;
      while (pos < source.length && source.charAt(pos) !== "]") pos += source.charAt(pos) === "\\" ? 2 : 1;
      pos += 1;
    } else if (ch === "(") {
      pos += 1;
      if (source.charAt(pos) === "?") {
        if (source.charAt(pos + 1) === "<" && source.charAt(pos + 2) !== "=" && source.charAt(pos + 2) !== "!") {
          var close = source.indexOf(">", pos);
          pos = close < 0 ? source.length : close + 1;
        } else {
          pos += source.charAt(pos + 1) === "<" ? 3 : 2;
        }
      }
      atom.group = parseAlternatives();
      pos += 1;
    } else {
      pos += /[\uD800-\uDBFF]/.test(ch) ? 2 : 1;
    }
    return atom;
  }
  function parseAlternatives() {
    var alts = [];
    var seq = [];
    while (pos < source.length && source.charAt(pos) !== ")") {
      if (source.charAt(pos) === "|") {
        alts.push(seq);
        seq = [];
        pos += 1;
        continue;
      }
      var atom = parseAtom();
      atom.quant = readQuantifier();
      if (atom.group && atom.quant && atom.quant.max > 8) repeated.push(atom.group);
      seq.push(atom);
    }
    alts.push(seq);
    return alts;
  }
  // An atom whose match length can vary: a quantifier with a range, or a group with such an alternative.
  function flexibleAtom(atom) {
    var q = atom.quant;
    if (q && q.min !== q.max) return true;
    return atom.group !== null && atom.group.some(flexibleSeq);
  }
  function flexibleSeq(seq) {
    return seq.every(flexibleAtom);
  }
  while (pos < source.length) {
    parseAlternatives();
    pos += 1; // a stray ")" ends a top-level run; validated patterns have none
  }
  return repeated.some(function (alts) { return alts.some(flexibleSeq); });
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

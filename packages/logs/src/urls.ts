// URL redaction shared by `scrubLogText` and `scrubWindowCrashText`, as Rust `redact_url_text`.

// Characters that end a URL wherever they are, and those that also end one without a query.
const URL_HARD_END = /[\s"<>`]/;
const URL_END = /[\s"<>`)\]},']/;
// "://", or ":\/\/" as JSON may escape it.
const SCHEME_MARKER = /:(?:\/\/|\\\/\\\/)/;

function redactUrlToken(token: string): string {
  const beforeFragment = token.split('#')[0] ?? token;
  const queryAt = beforeFragment.indexOf('?');
  const head = queryAt >= 0 ? beforeFragment.slice(0, queryAt) : beforeFragment;
  const slashAt = head.indexOf('/');
  const authority = slashAt >= 0 ? head.slice(0, slashAt) : head;
  const path = slashAt >= 0 ? head.slice(slashAt) : '';
  const hostPort = authority.split('@').at(-1) ?? authority;
  return `${hostPort}${path}${queryAt >= 0 ? '?[redacted]' : ''}`;
}

function searchFrom(text: string, pattern: RegExp, from: number): number {
  const at = text.slice(from).search(pattern);
  return at < 0 ? text.length : from + at;
}

/**
 * Length of the URL at the start of `after`, the text following `://`, as Rust `url_token_end`:
 * a comma, bracket or apostrophe does not end a URL inside its userinfo, nor one that goes on to
 * a query or fragment. Where prose and URL cannot be told apart, more is redacted.
 */
function urlTokenEnd(after: string): number {
  const run = after.slice(0, searchFrom(after, URL_HARD_END, 0));
  const authority = run.slice(0, searchFrom(run, /[/?#]/, 0));
  let from = authority.lastIndexOf('@') + 1;
  if (after[from] === '[') {
    // A bracketed IPv6 host: its `]` does not end the URL.
    const close = after.indexOf(']', from);
    if (close >= 0 && !URL_END.test(after.slice(from + 1, close))) from = close + 1;
  }
  const end = searchFrom(after, URL_END, from);
  const mark = searchFrom(run, /[?#]/, from);
  if (mark === run.length) return end;
  // A second URL before the `?` is redacted on its own, so that it loses its userinfo too.
  if (mark > end && SCHEME_MARKER.test(run.slice(end, mark))) return end;
  const core = run.replace(/[)\]},'.;:]+$/, '').length;
  return searchFrom(run, /[)\]},']/, core);
}

/** Drops userinfo and fragment from each `scheme://` URL and replaces its query. */
export function redactUrlTokens(text: string): string {
  const scheme = /[A-Za-z][A-Za-z0-9+.-]*:(?:\/\/|\\\/\\\/)/g;
  let out = '';
  let copied = 0;
  for (let match = scheme.exec(text); match; match = scheme.exec(text)) {
    const start = match.index + match[0].length;
    const end = start + urlTokenEnd(text.slice(start));
    out += text.slice(copied, start) + redactUrlToken(text.slice(start, end));
    copied = end;
    scheme.lastIndex = end;
  }
  return out + text.slice(copied);
}

/**
 * Redacts the value of a `?name=` or `&name=` whose name carries a signature, token or credential,
 * so that a signed query is covered on a bare path too.
 */
export function redactSignedQueryValues(text: string): string {
  return text.replace(
    /([?&](?:sig|[A-Za-z0-9_-]*(?:signature|token|credential)[A-Za-z0-9_-]*)=)([^\s"<>`&]+)/gi,
    (match, name: string, run: string) => {
      // A comma or bracket inside the value does not end it; closing punctuation stays.
      const value = run.replace(/[)\]},'.;:]+$/, '');
      if (value === '' || value === '[redacted') return match;
      return `${name}[redacted]${run.slice(value.length)}`;
    },
  );
}

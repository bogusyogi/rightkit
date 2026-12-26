# Changelog

## 0.1.5
- Security (not compiled): the phishing scan reads a link's host with the `url` crate (new dependency), as a browser does, so IDNA, percent-encoded, legacy IPv4, trailing-dot and no-`//` spellings are flagged.

- Security (not compiled): a link to a raw IP address written with a backslash or user data got no warning.

## 0.1.4
- Search: `from:a OR from:b` searched only b, and a repeated filter such as `label:work -label:done` replaced the first. Both are now refused by name. Not compiled.
- Search: `-subject:`, `-filename:`, `-has:`, a negated date or size and `-is:starred` were applied as if not negated. They are now refused by name; `-is:read` and `-is:unread` work. Not compiled.
- Security: one letter such as a Turkish dotted I before a link made the phishing scan miss every later link, or fail. The scan now keeps its place. Not compiled.
- Security: a sender could write `dmarc=pass` into a comment or address of the authentication header and turn a fail into 'Verified'. Only the verdict that opens each part is read, and an SPF or DMARC fail wins over a pass. Not compiled.

- Search: a clock time (`10:30`) and a reply or forward prefix (`Re:invoice`, `Fwd:invoice`) are text; they were refused as unknown operators. Any other unknown operator is still refused by name. (bogusyogi/mailright#81)
- Search: curly quotes mark a phrase like straight ones. macOS replaces typed quotes with curly ones, so a phrase search was refused as an invalid operator. (bogusyogi/mailright#14)

## 0.1.3

- Search: `search_threads_sorted` ranks text queries by relevance; a rejected query is an error; `in:spam`/`in:trash`/`in:anywhere` reach past all-mail scope; `in:` and flag filters are no longer dropped by the candidate paths.

## 0.1.2

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.1

- Added the candidate-driven search planner (`search::planner`, `candidates`, `dense`, `operator_first`, `scope`, `enrich`, `snippet`, `thread_sql`) and the `SearchStore` / `SearchRow` traits a host implements to run it against its own database. Additive; moved from MailRight (src-tauri db/search).

## 0.1.0 (unreleased)

- First RightKit release, moved from MailRight (src-tauri db/search query/terms/predicates/paging, db/semantic/fusion, trust, webimg dimensions/trackers).

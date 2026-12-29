# Changelog

## 0.4.10

- Dependency: `rusqlite` 0.41 -> 0.43, with fixes for use-after-free bugs. A consumer that names `rusqlite` types directly moves to 0.43 with this release.

## 0.4.9

- The number before this one is on crates.io with other code: everything since that publication is in this version.
- **Fixed**: `ranked_select`, `ranked_join_select` and `fts_snippet_expr` refuse a table name that is not a plain identifier (`None` or an empty string). Not compiled.
- **Fixed**: a query of only operators with no value (`from:`) matches nothing instead of every row; `from: bob` still searches `bob`. Not compiled.
- Fixed: the BM25 index folds terms as the matcher does, so `Straße` and `STRASSE` match, and inserts check duplicate ids without a scan. Not compiled.
- Fixed: a re-indexed file keeps its latest size in the filename index. Not compiled.
- Fixed: an unclosed attribute quote no longer drops the text after its tag from the index. Not compiled.
- A search page that stops at its deadline or on cancel now always returns a cursor to continue from, so a large search is no longer cut short without a way to resume. Not compiled.

## 0.4.8

- **Fixed** (not compiled): a line over the scan ceiling skips its file instead of stopping the whole search.
- **Fixed** (not compiled): HTML without `</head>` keeps its body text, and `</header>` is no longer read as `</head>`.
- **Added:** `html_text::decode_entities(text)`: character references decoded, tags and whitespace kept. `rightkit-mail-store` now uses this module instead of its own copy. Not compiled.

## 0.4.7

- **Added:** `Syntax::with_text_prefix(is_text)`: words before a colon that are text and not an unknown operator (bogusyogi/mailright#81).
- **Added:** `fts::exact_and_match(terms)`, the `AND` counterpart of `exact_or_match` (#851).
- **Added:** `Compiled::ranked_join_select(select_list, fts_table, join_sql)`, a `ranked_select` that can join another table while the `MATCH` stays in the outer query (#1133).

## 0.4.6

- **Added (feature `workspace-grep`):** `grep_stream::stream_page`, a byte-streaming resumable workspace search with a per-file `authorize_read` hook, multiline mode, separate before/after context, a mid-file byte cursor and bounded oversized-line handling (#580).

## 0.4.5 (unpublished)

- **Test build: bundled SQLite as a dev-dependency (#1560).** `rusqlite` with `bundled` is a dev-dependency again, so the crate's test build links on a host with no system SQLite (Windows: `LNK1181 sqlite3.lib`). The library's features are unchanged; the application still picks the SQLite backend.

## 0.4.4

- **Added: exact-term MATCH builder and weighted BM25 projection (#851).** `fts::exact_or_match(terms)` builds one FTS5 MATCH from exact quoted terms joined by `OR` (no prefix matching; punctuation-only terms skipped). `Bm25Weights::new(&[f64])` validates per-column weights, and `Compiled::ranked_bm25_select(select_list, fts_table, &weights, limit)` ranks by `bm25(...)` ascending and bounds the rows (`limit` 1 to 100000). Weights must match the FTS table's column count.
- **Added: FTS5 schema management (#418).** `fts::Fts5Table` generates `CREATE VIRTUAL TABLE IF NOT EXISTS ... USING fts5(...)` (tokenizer, external content table and content rowid), the `'rebuild'` statement, the drop statements, and the three insert/delete/update sync triggers for an external-content table. Names are checked as plain identifiers; nothing is interpolated unchecked.
- **Added: in-memory BM25 ranker (#418).** `bm25::Bm25Index` ranks caller documents (Okapi BM25, `k1` 1.2 and `b` 0.75 by default; `with_parameters` to change). Insert, remove and search; equal scores sort by id.
- **Added (feature `workspace-grep`): workspace regex search (#580).** `grep::grep_page(&GrepRequest, &AtomicBool)` walks a root that honours `.gitignore` and `.ignore` (also outside git), with an optional override glob; modes content (with context lines), files-with-matches and count; per-page budgets for results, files, bytes and a deadline; statuses Complete, Truncated, Cancelled and Deadline. Binary files and files over `max_file_bytes` are skipped and counted. The cursor is versioned and bound by SHA-256 to root, pattern, glob, case mode, mode and context; a cursor whose file has gone returns `CursorStale`.

## 0.4.3

- `Compiled::ranked_select(select_list, fts_table)`: a select with the free-text MATCH in the outer query, so `snippet()`, `bm25()` and `rank` work (#1133). Bind `fts_match` first, then `params`.

## 0.4.2 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.4.1 (unpublished)

- `html_text::html_to_text`: HTML to indexable plain text (drops tags, attributes, comments, script/style/head; decodes entities; collapses whitespace). No dependency. Moved from MailRight (db/fts_text.rs). Existing API unchanged.
- Dependency: `rusqlite` 0.40 -> 0.41 (filename index); no source change. (rightkit#1284)

## 0.4.0 (2026-10-17)

- **Keyset paging (Orthic-Labs/rightkit#598):** `Keyset::range_bound()` (opt-in, no public field added) adds a redundant bound on the first sort column when a cursor is given (`<=` for `desc`, `>=` for `asc`), so an index on that column can seek to the page. It selects no row the cursor predicate would not; without a cursor nothing is added.
- **New `Compiled::page_clauses(&keyset, after) -> PageClauses`** (`#[non_exhaustive]`, with `where_sql`, `params`, `order_by`): the predicate and ordering of one page without a `LIMIT`, for a caller-built statement such as a CTE chain with its own marker-substituted `LIMIT`. `Compiled::page` is now built on it and emits the same SQL and parameter order as before.
- **Documented:** a `Keyset` sort expression is inserted verbatim, so a scalar subquery resolving a lookup tiebreak per row is valid. Tests in `tests/paging.rs`. Not compiled or run locally; CI is the compiler.
- **Cursor-side expressions (Orthic-Labs/rightkit#598, completed):** `Keyset::cursor_expr(column, sql, params)` replaces the cursor value's `?` for one sort column with a SQL fragment that binds its own params first (e.g. `COALESCE((SELECT rowid FROM messages WHERE account_id = ? AND id = ?), -1)`). The sort order and `ORDER BY` are unchanged. `CursorError` gains `ColumnOutOfRange` and `ExprBindCount` (`#[non_exhaustive]`). `Param` now derives `Eq`. Tests in `tests/cursor_expr.rs`. Not compiled or run locally; CI is the compiler.
- Orthic-Labs/rightkit#166 and #172 were already implemented in 0.4.0 (see that section); no source change in this unreleased batch.

## 0.4.0

**Why:** MailRight (bogusyogi/mailright#8) found `ChildScope` (0.3.0) could not express its thread predicates (Orthic-Labs/rightkit#166). **0.x breaking, in the narrow sense below; existing `ChildScope::new` / `Schema::scope` callers compile and behave unchanged.** Not compiled or run locally; CI is the compiler.

- **Breaking (source):** `ChildScope` gained public fields (`negated_text_like`, `negated_text_unescaped`, `op_sources`), so a struct-literal `ChildScope { from, link }` no longer compiles; use `ChildScope::new`. `Binding`, `ValueKind` and `CompileError` gained variants and are not `#[non_exhaustive]`, so an exhaustive `match` over them in a caller needs new arms. With none of the new items used, the compiled SQL and params are byte-identical to 0.3.0.
- **New `Binding::SqlMulti { sql, kinds }`:** a fragment with one `?` per entry of `kinds`; the operator value is converted by each kind and bound in order (e.g. a recipient `EXISTS` matching an address prefix or an `@domain` suffix). `Binding::Sql` (exactly one `?`) is unchanged. A `?` count different from `kinds.len()` is `CompileError::BindCount`; a `?` inside a SQL string literal is not supported.
- **New `ValueKind::Prefix` (`value%`) and `ValueKind::Suffix` (`%value`):** `LIKE` patterns with `%`, `_` and `\` in the value escaped (use `ESCAPE '\'` in the SQL), like `Contains`.
- **New `ChildScope::negated_text_like(&[columns])`:** in a scope, a negated free-text term drops the parent when any listed column `LIKE`s the term (contains, escaped) or the FTS table matches it: one `NOT EXISTS` per term with one bind per column plus one for FTS (subject LIKE, snippet LIKE, FTS MATCH = three). Default (no columns) is the 0.3.0 FTS-only behaviour.
- **New `ChildScope::op_source(op, from, link)` and `OpSource`:** an operator whose columns live in another child table (`-label:` over `thread_labels`) is evaluated over its own source: `-op:` becomes `NOT EXISTS (SELECT 1 FROM <from> WHERE <link> AND ...)`, and positive `op:` terms share one `EXISTS` over that source. Any number of sources; each operator maps to one. Using such an operator inside an OR group is `CompileError::OpSourceInOrGroup` (it cannot be expressed across sources).
- **New `Binding::SqlByShape { domain, address, bare, lowercase }` and `ShapeSql { sql, kinds }` (Orthic-Labs/rightkit#172):** one operator, three SQL fragments, picked from the trimmed value: starts with `@` -> `domain`; else contains `@` -> `address`; else `bare`. Each fragment is checked and bound like `SqlMulti` (`BindCount` applies to the selected fragment). The value is always trimmed; `lowercase: true` also lowercases it (`str::to_lowercase`) before conversion. The `@` stays in the value, so `ValueKind::Suffix` on a domain gives `%@corp.com`. Works scoped (positive, negated) and unscoped.
- **New `ChildScope::negated_text_unescaped()` (and public field `negated_text_unescaped`) (#172):** with `negated_text_like` columns, negated free text is matched verbatim: `col LIKE ?` with no `ESCAPE` clause and the pattern `%term%` with `%`, `_` and `\` left as `LIKE` characters, and a term without an alphanumeric character is kept (LIKE columns only, no FTS bind) instead of skipped. The default stays escaped and alphanumeric-only, which is the intended product behaviour; this only reproduces an app's own unescaped match. No effect without `negated_text_like` columns. FTS binds for alphanumeric terms stay aligned.
- **All values stay bound parameters;** only the static fragments supplied by the schema are in the SQL text.
- **Tests:** `tests/scope_e2e.rs` (multi-bind, three-way negated text, negation and positive terms over a second child table, mixed negation sources, error cases, injection-shaped and wildcard values; #172: value-shape SQL with lowercase on/off, per-shape params, selected-shape bind count, verbatim vs escaped negated text, non-alphanumeric terms, aligned FTS binds, injection-shaped values for both). Also fixed the pre-existing `unscoped_schema_is_unchanged` expectation, whose Rust string literal had a single backslash (`'\'`, which is just `'`) instead of `'\\'`.

## 0.3.0

**Behaviour change: folding is now Unicode default case folding (fold version 2).** Nothing here was compiled or run locally; verification is the CI run.

- **`fold` changed:** it was `str::to_lowercase`; it is now per-character full case folding: `ß`/`ẞ` -> `ss`, `Σ`/`σ`/`ς` -> `σ` (final sigma), `ſ` -> `s`, `µ` -> `μ`, Greek variant letters (`ϐ ϑ ϕ ϖ ϰ ϱ ϵ`), Latin ligatures U+FB00..U+FB06, and the expansions `ŉ ǰ ΐ ΰ և ẖ ẗ ẘ ẙ ẚ`. Coverage is stated in the `fold` module docs; Greek ypogegrammeni capitals (U+1F80..U+1FFC), Armenian ligatures and Cherokee still fold as `to_lowercase` does. No new dependency (`caseless` and `unicode-normalization` are not dependencies of this crate).
- **New:** `FoldOptions { turkic }` (`FoldOptions::turkic()`), `fold_with`, `folded_len`, `TextMatcher::with_options`. Turkish/Azeri folding (`I` -> `ı`, `İ` -> `i`) is opt-in; the default is locale-neutral. Index and query must use the same options.
- **New:** `FOLD_VERSION` (2; 1 was `to_lowercase`), `check_fold_version(stored) -> Result<(), RebuildNeeded>`. This crate persists no index (the FTS5 predicates leave folding to SQLite; the matcher and filename index fold in memory), so there is nothing to migrate here. A consumer that stores folded text must store `FOLD_VERSION` beside it and rebuild on `RebuildNeeded`.
- **Same folding everywhere:** `TextMatcher` (match and snippet offsets, now exact because folding is context-free), `FilenameIndex` (basename, query and extension; were `to_lowercase`), `snippet::excerpt_around` and `snippet::contains_any_term` (were `to_lowercase`; `excerpt_around` now maps the folded hit back to a source character even when folding changes the character count).
- **Behaviour for existing consumers:** more things match (`ß`/`ss`, `ς`/`σ`, ligatures); `Σ` at a word end no longer folds to `ς`, so anything stored with the old `fold` must be refolded. There is still no diacritic stripping and no normalisation, as before.
- **Tests:** `tests/fold.rs`.

**Additive: parent/child match scope (Orthic-Labs/rightkit#135).** No existing item changed; without a scope the output is byte-identical. This section is additive on its own; the release already needs a minor bump (0.3.0) for the fold change above. Not compiled or run locally; CI is the compiler.

- **New `ChildScope { from, link }`** (`ChildScope::new`) and **`Schema::scope(ChildScope)`**. Bindings and the FTS `rowid_expr` then describe the child row (e.g. a message) and the `WHERE` body filters the parent (e.g. a thread). All positive terms compile to one `EXISTS (SELECT 1 FROM <from> WHERE <link> AND ...)`, so they co-occur in one child row. Each negated operator term and each negated free-text term compiles to its own `NOT EXISTS (SELECT 1 FROM <from> WHERE <link> AND <un-negated term>)`, so `-from:x` drops the whole parent when any child matches. OR groups stay inside the positive `EXISTS`. A query with only negated terms emits only `NOT EXISTS` clauses.
- **Tests:** `tests/scope_e2e.rs` (SQLite threads over messages with FTS5).

## 0.2.1

**Additive release.** Every change below is a new item. No existing type, function, variant or field changed, so 0.2.0 callers compile unchanged and the `pulse` pin (`=0.2.0`) is unaffected. Nothing in this entry was compiled or run locally; verification is the CI run.

- **New module `fold`:** `fold(&str) -> String`, `str::to_lowercase` with no normalisation. Std-only, by design. Limits: decomposed accents (`e` + U+0301) do not match precomposed ones (`é`); `İ` folds to two characters; a word-final `Σ` folds to `ς`.
- **New module `matcher`:** `TextMatcher` evaluates free text over explicit haystacks (case-folded substring, AND across haystacks, contiguous phrases, OR groups, negation, `%` and `_` literal). `matches_with(eager, lazy)` calls `lazy` only when `eager` cannot decide. `snippet(text, max_chars)` returns a `Snippet` of `Span`s around the first hit. Types `MatchError` (`MixedOrGroup`) and `Snippet` (`#[non_exhaustive]`).
- **New `Query::literal(&str)`:** the whole trimmed input as one phrase; operators, quotes, `OR` and `-` are not interpreted.
- **New `Query::filters_only(&self)`:** operator terms and operator-only OR groups, with free text removed. Build the `TextMatcher` from the full query first; `TextMatcher::new` refuses a mixed OR group, and `filters_only` drops it.
- **New module `page`:** keyset paging. `Keyset` (`asc`, `desc`), `Cursor` (`new`, `values`, `encode`, `decode`), `CursorError` (`Malformed`, `Arity`, `EmptyKeyset`; `#[non_exhaustive]`), `PagedSql`, and `Compiled::page(select_from, keyset, after, limit)`. The last keyset column must be unique. An empty keyset returns `CursorError::EmptyKeyset`.
- **New module `scan`:** `ScanBudget::new(max_rows, chunk)`, `scan_page(after, limit, budget, fetch, key, matches) -> ScanPage<T>` (`#[non_exhaustive]`, with `hits`, `next`, `scanned`), and `read_text_prefix(path, max_bytes)`, which drops an incomplete trailing UTF-8 sequence. A needle that straddles the caller's byte cap is missed.
- **Root re-exports:** `fold`, `MatchError`, `Snippet`, `TextMatcher`, `Cursor`, `CursorError`, `Keyset`, `PagedSql`, `read_text_prefix`, `scan_page`, `ScanBudget`, `ScanPage`. The existing exports are unchanged.
- **Tests:** `tests/matcher.rs`, `tests/paging.rs`, `tests/scan.rs` and `tests/history_e2e.rs` (SQLite table plus transcript files, scan strategy).
- **No new dependencies.** `rusqlite` and `tempfile` were already dev-dependencies.

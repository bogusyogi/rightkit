# Changelog

## 0.3.2

- `gmail::DeltaOutcome` gains `throttled_ids`, the messages Gmail refused for its rate limit; they were only counted. Code that builds one adds the field.
- Added `gmail::refetch_messages` and `gmail::Refetched`: fetch messages by id that an earlier delta could not.

## 0.3.1

- Added `discovery::CalendarEventRecord` and `discovery::events_with_deleted` (querying `showDeleted=true` and preserving Google Calendar's `status == "cancelled"` flag) so callers can retire cancelled calendar events explicitly without inferring deletions from omitted pages.
- Fixed `gmail::run_delta_sync_typed` to accumulate distinct fetched message IDs incrementally as pages arrive and stop requesting further history pages once `DELTA_FETCH_MAX` is reached at a checkpointable record ID, preserving indivisible first-record progress and using the mailbox head history ID only on true exhaustion.

## 0.3.0

- **Data loss:** `people::update_contact` writes only the fields that changed, and a phone number or address that stays keeps its label. Saving a contact dropped the labels of all of them. New `people::merge_contacts` carries every field of the duplicates over before it deletes them, and refuses contacts with different birthdays or genders. A change to addresses or numbers is refused when not every one of them was on screen (a list holds 100), and a merge keeps the phonetic name of a duplicate with the same name. A merge keeps both labels of a number or address saved under two, whole notes, and phonetic spellings it cannot put in the name (in the note). A contact changed since it was loaded asks for a reload. Not compiled. (audit 029-1)
- Fix: a reconcile that could not read a message moved the cursor past it, so it was never noticed. The old cursor is kept and the next pass reconciles again. Not compiled.
- Fix: an attachment or .eml over about 24 MB failed to download, over the 32 MB limit of an ordinary answer. These reads use the bulk limit (`Google::get_bulk_json`, additive). Not compiled.
- Fix: a delta with many changes (600 mails marked read) ran past the pass deadline, stored nothing and started again each time. A pass now takes 150 messages and moves the cursor to there; the next pass goes on. `gmail::HistoryRecord` gains `id` (breaking for code that builds one). Not compiled.
- Additive: `google::classify_mint_error` is public, so a host names a refused token as this client does. Not compiled.
- Breaking, fix: `calendar::update_event` takes an `EventPatch`, what the user changed, and sends nothing else. An edit used to write an empty description and location over the ones on Google, to reset the guests' answers and to ask for a new Meet link. A whole series moves as far as the open occurrence was moved (`SeriesMove`), instead of starting there. Written, not compiled.
- Fixed: a `discovery::discover` reconcile that could not read a message left it out and returned the new cursor, so that message could be skipped for good. It now lists that id in `ids` with the others; the caller sees the failure from `discovery::fetch`. `discover` keeps the old cursor, as above. `discover_checked` returns the new cursor, so newer mail keeps arriving, and its caller has to keep the id to read it again: a later discovery need not name it. Such an id is listed without the `not_before_ms` check. A 404 is not listed. Written, not compiled.
- Fixed: a reconcile cut its `ids` to `IDS_MAX` (100) while the cursor moved on; it now returns every id it listed. `IDS_MAX` now bounds only a delta. Written, not compiled.
- Fixed: a delta with more than `DELTA_MAX` changes dropped the ids it had failed to read when it turned into a reconcile; they are read again and kept. If one was throttled, so its id is unknown, `discover` returns a rate-limit fault and the cursor stays. Written, not compiled.
- Added `discovery::discover_checked` and `discovery::Checked` (additive): a reconcile's unread ids, the new messages a delta had read that the reconcile did not list, and whether its listing was full. A reconcile still lists only the newest `reconcile_max`, and `discover` alone does not say what it left out. Written, not compiled.
- Added `google::Google::for_loopback(address)` (additive): a client whose Gmail calls go to a stand-in on this computer, so a test can prove what a caller sends. Only `http://127.0.0.1:<port>` or `http://[::1]:<port>` is taken; it takes no token and sends a made-up one, follows no redirect, uses no proxy and refuses every service but Gmail. No setting or environment variable reaches it. Written, not compiled.
- Added `drafts::get_draft_with`, `drafts::send_existing_draft_with`, `labels::create_label_with` and `attachments::download_attachment_with` (additive): the same calls through an authorised client.
- Breaking: `discovery::Fault::Text` is removed. Nothing produced it since `discover` reads the delta through `run_delta_sync_typed`. Written, not compiled.

## 0.2.7
- Fix: message fetches are counted against Gmail's quota per account (6,000 units a minute; a whole message costs 60). Sync waits at 5,000 and the archive download at 3,000, so what the person does is no longer refused with a 403.
- A full sync fetches headers only (`FullSyncApi::message_headers`, additive, defaults to `message`); `fetch_full_batch_reporting` is the archive download's call and waits for quota, `fetch_full_batch` never waits.

## 0.2.6
- Breaking: `attachments::AttachmentMeta` gains `content_id_unknown`, serialized only when true.
- Breaking: `gmail::FetchedAttachment` gains `content_id`.
- Added `gmail::fetch_full_batch_reporting` (additive): `fetch_full_batch` plus its rate-limit replies and longest Retry-After.
- Added `attachments::inline_images_reporting` (additive): `inline_images` plus whether every referenced image was fetched.

- Add `calendar::message_invite` / `answer_invite` (the invite inside a Gmail message, answered with `attendeesOmitted`) and `filters::replace_filter`; `FilterInfo` gains `query` and `has_attachment`.
- `build_raw_mime` strips control characters from every header value (no CR/LF injection), sends `data:` images of an HTML body as `multipart/related` `cid:` parts and accepts a reference chain in `in_reply_to`; added `gmail::invalid_recipient`. `AttachmentMeta` gains `content_id`.
- Added `gmail::is_unsent_send(error)` (additive): true when a failed send provably never reached Gmail.
- `google::classify_send_error` follows `HttpError::request_may_have_been_delivered`, so a non-idempotent call that failed after the server answered (refused redirect, oversized or unreadable body) is `Uncertain`, not `Transient`.
- Added `gmail::fetch_sync_reporting(client_id, client_secret, refresh_token, start_history_id) -> (Result<SyncWork, String>, SyncStats)` (additive; MailRight #15): `fetch_sync` plus the pass's HTTP 429 count (client-level retries included), longest Retry-After, longest and total retry wait, and peak parallel message fetches. Numbers only. The shared `google::http_client` now carries an attempt observer, so a caller must not attach its own. Written, not compiled.
- `gmail::list_drafts` reads every page; it read only the first, so drafts past it were not found.
- `Google::post_json`: a 2xx answer whose body cannot be read is now `GoogleError::Uncertain`, not `Parse`. A send answered that way counts as delivery unknown, so it is not retried and cannot be sent twice.
- Added `drive::file_size(client_id, client_secret, refresh_token, file_id) -> Result<u64, String>` (additive): the stored size of a binary Drive file, shared drives included, so a caller can refuse an oversized file before downloading it. Google-native files (Docs, Sheets, Slides) have no stored size and return an error.
- Added `google::hold_writes(on_refused)` and `google::WRITES_HELD` (additive): a one-way process switch. Once set, every request through `Google` other than a GET or the Calendar freeBusy POST (uploads, batch label changes and deletes included) is refused before any network use as `GoogleError::Http { status: 403 }` with `WRITES_HELD` as its body, so a send fails as certainly not sent, never as uncertain. `oauth::run_flow` returns `Err(WRITES_HELD)`. Token refresh is unaffected. Requests a caller makes itself through `google::http_client` are not covered. `on_refused` gets the method and host of each refusal, never a path or content.

## 0.2.5

- F05 (audit R2 W2-02, bogusyogi/rightkit#2099): the Gmail batch fetch no longer retries before Google's Retry-After. When the advised wait is over `MAX_BACKOFF` (60 s) it returns the `RateLimitedAfter` error with the full wait instead of sleeping a shortened one. Requires rightkit-http 0.4.2, whose `RetryPolicy::delay` no longer shortens a Retry-After.

## 0.2.4

- Added `gmail::run_delta_sync_typed<A: IncrementalSyncApi>(g, start_history_id) -> Result<DeltaOutcome, GoogleError>` (additive; Pulse issue #657): `run_delta_sync` with the failure kept as the typed `GoogleError`, so a caller matches on `Auth`, `RateLimited`, `Http { status, .. }`, `Parse` or `Transient` instead of the text of its `Display`. `run_delta_sync` stays with its `Result<_, String>` signature and now calls it.
- `discovery::discover` reads the delta through `run_delta_sync_typed`, so that failure is now `Fault::Google(error)`. `Fault::Text` stays so existing matches compile, and is no longer produced. Written, not compiled.

## 0.2.3

- Dependency `rightkit-fs` now enables `fs` as well as `digest` (`send_limits` writes private files). Not compiled.
- `oauth::SCOPE` gains `https://www.googleapis.com/auth/drive.appdata` (ME-4: sync through the owner's own Drive app folder, `rightkit-sync`'s `drive` backend). A scope added to the sign-in list is requested only by new sign-ins: an account connected before keeps its grant, which lacks the scope, so app data folder calls fail with 403 until the owner reconnects once (everything else is unaffected, as with the earlier contacts change). The scope is also needed on the OAuth consent screen of the Cloud project the host registered, which is the host's own step. Written, not compiled.
- Added `calendar::create_event_with(g: &Google, calendar_id: &str, ev: EventInput) -> Result<CalEvent, String>` (additive): `create_event` through an authorised client such as `Google::with_store`, with no refresh token. The same request, `EventInput` and `CalEvent`; `create_event` stays and now calls it. The request sends `sendUpdates=all`, so Google emails any attendee named in `ev.attendees`. Written, not compiled.

## 0.2.2

- Added authorised-client variants for sending (AG-6), additive: `gmail::send_message_with(g: &Google, raw_mime: &str, thread_id: Option<&str>) -> Result<SentRef, String>`, `drafts::create_draft_with(g: &Google, raw_mime: &str, thread_id: Option<&str>) -> Result<(String, Option<String>), String>` and `gmail::modify_labels_with(g: &Google, ids: &[String], add: &[&str], remove: &[&str]) -> Result<(), String>`. They take a `Google` (for example `Google::with_store`) instead of a client id, secret and refresh token; the requests, error text and the uncertain-send classification are those of `send_message`, `create_draft` and `modify_labels`, which stay and now call them. Written, not compiled. No unit tests, per the 2026-11-03 rule.

## 0.2.1

- Added `Google::with_store(client_id, client_secret, account, store)`: a client whose refresh token lives in a caller-supplied `rightkit_oauth::TokenStore` instead of being passed as a string. Access tokens are minted from, and refreshed back into, that store; a missing or revoked grant surfaces as `GoogleError::Auth`, with no re-seeding and no retry loop. Clones share one token holder. `Google::new` and every string-taking function are unchanged.
- Added `oauth::AccessTokens::with_store`, `oauth::provision_refresh_token(store, account, refresh_token)` (writes a sign-in's refresh token into a store as an expired grant) and, behind the new `sealed-store` feature, `oauth::sealed_file_store(root, key)` over `rightkit-oauth`'s `SealedFileTokenStore`. The 32-byte key is the caller's to supply from a service-manager credential; nothing here reads a key from disk.
- Added `gmail::fetch_sync_with(&Google, start_history_id)`, `fetch_sync` over a caller-built client; it is now re-exported from `gmail` (the function existed in the private `sync_full` module but was unreachable).
- Calendar reads now follow `nextPageToken`. Added `calendar::list_calendars_with` and `calendar::list_events_with` (over a `&Google`, returning `Paged<T>` with a `truncated` flag), `calendar::PageCap { max_pages, max_items }` (default 40 pages, 10,000 items) and `calendar::Paged`. `list_calendars` and `list_events` keep their signatures and now return every page up to the default cap; before, they returned only the first page (up to 250 and 2,500 items). `list_events` now escapes the calendar id in the URL path (an id containing `#` used to cut the request short).
- `Google` now implements `Debug`, printing `Google { [redacted] }`.
- New feature `sealed-store` (off by default), enabling `rightkit-oauth/server`.
- Known limits: `SealedFileTokenStore` fails closed on Windows (the intended host is Linux); the resolver deletes the stored grant on `invalid_grant`; a sealed-store failure surfaces as `GoogleError::Parse`, not a store-specific variant.

## 0.2.0

- Requires `rightkit-http` 0.4.0 (a breaking release), so this release is breaking too.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from MailRight (mailright src-tauri google, gmail, calendar, drive, people, tasks, meet, labels, filters, mail_settings, drafts, attachments, oauth).

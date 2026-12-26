# Changelog

## 0.1.1

- Additive: `MetaCache`, a bounded cache of item metadata that drops the oldest entry, with `DEFAULT_META_CACHE_CAP`; and `DEFAULT_CANDIDATES_CAP` for `Candidates::make_room`. From the Stream app.

## 0.1.0

- A session key the credential store cannot keep is never written to a file: that sign-in lasts this run and `Account::session_only` says so. Sign-in holds its lock over both writes and puts the old key back when the record cannot be written.
- Errors and `Debug` output name hosts only. Unsupported streams carry reason codes. A manifest preview bounds its texts, drops control and direction characters and takes a logo only on public https; `shown` is that cleaning, for names the app lists, and a candidate view uses it.
- `merge_episodes` takes its counts and drops entries without a string id. Trackers on single-label, `.local` and `.internal` names are dropped.
- New crate, the neutral parts of a Stremio add-on client moved from a consumer app: bounded public-web requests and owner-only storage, add-on URL rules, typed stream candidates under opaque ids, and the account's session key in the OS credential store.
- Streams on private or loopback addresses, or host names that resolve to them, are refused; trackers naming such addresses are dropped.
- A session key still held in an account record is moved to the credential store on open. Key and email are one credential item.
- `inspect_addon` reads a manifest once for confirmation; `configure_page` and `take_offer` hold an add-on's settings page to one offer on its own host; `merge_episodes`; previews carry release date, runtime, genres and trailer, episodes their overview.
- No git dependency: the add-on protocol engine stays in the app.

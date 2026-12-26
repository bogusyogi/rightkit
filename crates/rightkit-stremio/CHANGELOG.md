# Changelog

## 0.1.0 (unpublished)

- Added bounded `MetaCache` (`DEFAULT_META_CACHE_CAP = 32`) and `DEFAULT_CANDIDATES_CAP = 1000` to cap resident engine memory across repeated metadata and stream lookups.
- Sign-in checks the credential store before the password is sent, holds its lock over both writes, and puts the old key back when the record cannot be written.
- New crate, the neutral parts of a Stremio add-on client moved from a consumer app: bounded public-web requests and owner-only storage, add-on URL rules, typed stream candidates under opaque ids, and the account's session key in the OS credential store.
- Streams on private or loopback addresses, or host names that resolve to them, are refused; trackers naming such addresses are dropped.
- A session key still held in an account record is moved to the credential store on open. Key and email are one credential item.
- No git dependency: the add-on protocol engine stays in the app.

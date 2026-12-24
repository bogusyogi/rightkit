# Changelog

## 0.1.0 (unpublished)

- New crate: the Stremio add-on engine moved from a consumer app.
- The account's session key moved from the account record to the OS credential store; a record that holds it is moved on open. Key and email are one credential item.
- Streams on private or loopback addresses, or host names that resolve to them, are refused; trackers naming such addresses are dropped.
- Add-ons adopted from the account are held to the URL rule and a count bound; home and search ask a bounded number of catalogues per add-on.
- The default add-on is added before the first install, concurrent plays no longer lose a record, and a full candidate table is cleared before a list goes in.

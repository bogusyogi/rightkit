# Changelog

## 0.1.0

- New: the mailbox Worker.
- Removal drops the removed key's messages and passes the lists to computers; a receiver's refusal; an unknown
  address is refused; at most 1 MiB unconfirmed per connection; indexed tables with running totals.
- Admits computers by the signed device list when `CIRCLE_ROOT` is set, and drops what a device taken off it left;
  `/health` says which list is used.

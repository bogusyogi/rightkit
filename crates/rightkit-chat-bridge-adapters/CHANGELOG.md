# Changelog

## Unreleased

- `deliver_received` (a received post goes through the hub's deliver worker) and `control::settle_delivery`; late `sent` and `held` updates are applied like a late `delivered` (bogusyogi/prana#437).

## 0.1.0

- First release: code moved out of `rightkit-chat-bridge` 0.3.11.

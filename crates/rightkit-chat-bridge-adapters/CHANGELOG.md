# Changelog

## 0.1.1

- Fixed (bogusyogi/prana#906, #622): a Claude chat that answers nothing but will hold (its `crossSessionInbound`, or a permission-mode mismatch) or refuse the message is now receipted `held` or `refused`, not `sent`.
- `deliver_received` (a received post goes through the hub's deliver worker) and `control::settle_delivery`; late `sent` and `held` updates are applied like a late `delivered` (bogusyogi/prana#437).

## 0.1.0

- First release: code moved out of `rightkit-chat-bridge` 0.3.11.

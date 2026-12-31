# Changelog

## 0.1.2

- Fixed (bogusyogi/prana#906): `deliver_claude::sender_reach` says for one sender whether a local Claude chat will take a message, hold it, refuse it or not be pushed to.
- Fixed (bogusyogi/prana#793): the restarted successor of an unnamed Claude chat could not reply, as the folder name it is listed under was compared with its missing name.
- Fixed (bogusyogi/prana#861): a parked message that got no wake line has its sender told `held`; when it is unclear whether the line was queued, the sender is told `sent`, delivery unknown, and no second line is queued. Requires `rightkit-chat-bridge-core` 0.1.3.

## 0.1.1

- Fixed (bogusyogi/prana#906, #622): a Claude chat that answers nothing but will hold (its `crossSessionInbound`, or a permission-mode mismatch) or refuse the message is now receipted `held` or `refused`, not `sent`.
- `deliver_received` (a received post goes through the hub's deliver worker) and `control::settle_delivery`; late `sent` and `held` updates are applied like a late `delivered` (bogusyogi/prana#437).

## 0.1.0

- First release: code moved out of `rightkit-chat-bridge` 0.3.11.

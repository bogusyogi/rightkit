# Changelog

## 0.1.3

- Fixed (bogusyogi/prana#906): an idle desktop chat whose `crossSessionInbound` setting holds or refuses is no longer listed as woken by a message.
- Fixed (bogusyogi/prana#861): a message parked for a Codex chat whose rollout cannot be read waited without end; once it has waited as long as a hook run counts, `chat_state_of` reads the chat as idle. A chat known to be busy is not steered. This state read removes no park record.
- `queue_parked_line` answers `not_started` when Codex did not start.
- The bridge names itself 0.3.15.

## 0.1.2

- The bridge names itself 0.3.14.

## 0.1.1

- Fixed (bogusyogi/prana#906, #622): a hold told after the send window left the sender at `sent`, and an expired hold was its own state. Both now reach the sender as `held` or `refused` with the reason and what to do; `peer_message_hold` frames count as holds.
- Fixed (bogusyogi/prana#905): `peers` and listings showed `wake unknown` for every live chat. `roster::reach_word` says `wake`, `queue`, `hold` or `none:<why>`; `wake_word` and capabilities are unchanged.
- Fixed (bogusyogi/rightkit#2470): a Claude chat's message was reported `picked-up` when its id alone was in the transcript (a header or wake line), and was lost from view behind more than 4 MB of later output. The body now stands between markers naming its length and SHA-256, and only a record holding every byte of it counts; each look reads what the chat wrote since the last one.
- Changed: a Codex body without those markers is never reported read from its header.
- `receipts::final_receipt`, `SENT` and `HELD` update states; `late_delivered` also reports `sent`, `held` and `refused`, and no longer calls a held message delivered (bogusyogi/prana#437).

## 0.1.0

- First release: code moved out of `rightkit-chat-bridge` 0.3.11.

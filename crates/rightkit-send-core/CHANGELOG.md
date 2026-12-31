# Changelog

## 0.1.1

- Fixed (bogusyogi/prana#1010): a second send made while the service was starting replaced the first without a word, and a send held for more than 60 seconds was dropped without a word. Every held send now goes out in order with its own content and named recipient (each is asked about where it needs a device), or is shown as not sent. A send made while a held one waits for a device is queued behind it and asked about in turn. The "not sent" note waits for a free screen and comes back if another card covers it, and a held send does not put the chooser over an incoming request.

## 0.1.0

- Split out of `rightkit-send` 0.6.4 with no change of behaviour: `net`, `proto`, `discovery`, Bonjour, `identity_store`, `handoff` and `hub` (bogusyogi/prana#563).
- Added: `proto::target_path`.

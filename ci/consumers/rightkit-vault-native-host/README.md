# rightkit-vault-native-host consumer (draft, W2-06)

Offline proof of the host's refusals, no browser, no engine, no files, no network. An in-memory `Upstream` stands in for the broker and records every call.

Proves: frame codec (round trip, clean close, truncated header and body, empty frame, oversize header refused without reading a body, oversize write refused); caller parsing and allowlist (Chromium and Firefox forms, wrong-length and out-of-alphabet ids, extra arguments, a Chromium id never admitting Firefox and the reverse, wildcard and empty manifests refused); protocol (top-frame only, cross-origin top mismatch, http, userinfo, look-alike, a non-matching or unknown item id never reaching `vault.reveal`, an upstream that returns an extra non-matching item is filtered by the host's own matcher, unknown methods and fields never reaching the upstream, engine error text never echoed, update of a non-matching item refused, oversize password refused).

Does not prove: real native messaging in Chrome, Edge or Firefox, the host manifest registration, the broker connection or engine identity check, `vault.capture` in the engine, content-script behaviour (G0-06 needs real browsers).

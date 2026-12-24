# rightkit-research-digest

Research digests: dated findings the caller supplies, planned onto free posting slots and applied as draft calendar entries (with their briefs). It fetches nothing and reads no clock: `now` is an input.

- `Digests` over a host-implemented `DigestStore`, which extends `rightkit-content-plan`'s `CalendarStore`. The host supplies the digest, application and slot-reservation tables; the label and brief type through `DigestConfig`.
- Calendar writes use `rightkit-content-plan::calendar` unchanged (`brief_put`, `calendar_get`, `calendar_put`).
- Ids derived from digest and entry ids are stored; their form is fixed in this crate.
- Depends on `rightkit-content-plan`, `rightkit-social-publish` (channel `Scope`, instants, transactions) and `rightkit-time`.

# rightkit-health

Typed health records (medication, allergy, condition, lab result, observation, visit) with namespace, person, scope, source, evidence, interval, status, provenance, verification and retention, and the read side of the health port.

Catalog capability: `health-records`. Not published (`publish = false`, version `0.1.1`).

## What it owns

- The six health record types, each with a `Meta`, and `Presence` (unknown, none reported, reported) for allergy, condition and medication.
- `select`: the one place a read is decided. Deny wins; a refusal for an unauthorised subject is the same `HealthError::NotFound` as a missing one; a model caller gets `Fact`s, never the record.
- Reuses `rightkit-profile` switches and the Health area's sensitivity floor; keeps no store and no second switch.

- DOM-2: `Timeline`, `confirmed_medications`, `trend` (fixed calculation, units kept), `PacketBuilder` and `ShareGrant`, `Reminder` (generic payload while locked), `urgent_care_guidance`, `extract_lab_text` and `bind_labs`, `enter_medication`, `erase` with `Purge` and `Tombstone`, `select_audited`, and the egress gate `decide` and `choose_route`. All non-read verbs are human-only.
- DOM-4: `Link` (read-only, one namespace and subject), `read_only_scopes`, `Vault` and `Secret`, `HostedDeclaration`, `Link::plan_sync` with `publish_sync`, `Link::verify_webhook`, `Link::disconnect` with `PurgeOffer`, and `ConnectAuditRow`. No network, no store, no environment.

Nothing here diagnoses, prescribes or advises. No type prints a value in `Debug`.

## Cargo features

None. The crate has no `[features]` table.

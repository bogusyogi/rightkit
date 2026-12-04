# rightkit-health

Typed health records (medication, allergy, condition, lab result, observation, visit) with namespace, person, scope, source, evidence, interval, status, provenance, verification and retention, and the read side of the health port.

Catalog capability: `health-records`. Not published (`publish = false`, version `0.1.0`).

## What it owns

- The six health record types, each with a `Meta`, and `Presence` (unknown, none reported, reported) for allergy, condition and medication.
- `select`: the one place a read is decided. Deny wins; a refusal for an unauthorised subject is the same `HealthError::NotFound` as a missing one; a model caller gets `Fact`s, never the record.
- Reuses `rightkit-profile` switches and the Health area's sensitivity floor; keeps no store and no second switch.

Nothing here diagnoses, prescribes or advises. No type prints a value in `Debug`.

## Cargo features

None. The crate has no `[features]` table.

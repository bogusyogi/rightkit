# rightkit-ledger

Typed finance records (account, transaction, bill, budget, liability, holding) in minor units with currency, with namespace, person, book, scope, source, evidence, interval, status, provenance, verification and retention, and the read side of the ledger port. No transfer or trade operation exists.

Catalog capability: `finance-ledger`. Not published (`publish = false`, version `0.1.0`).

## What it owns

- The six finance record types in minor units with a currency (no floating point), each with a `Meta`; an account is an opaque handle plus a label.
- `select`: the one place a read is decided. Deny wins; a record of an ungranted book is dropped; a refusal for an unauthorised subject is the same `LedgerError::NotFound` as a missing one; a model caller gets `Fact`s, never a record.
- Reuses `rightkit-profile` switches and the Money area's sensitivity floor; keeps no store and no second switch.

A read grant is not a mandate: no transfer, payment or trade operation exists.

## Cargo features

None. The crate has no `[features]` table.

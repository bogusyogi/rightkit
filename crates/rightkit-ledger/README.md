# rightkit-ledger

Typed finance records (account, transaction, bill, budget, liability, holding) in minor units with currency, with namespace, person, book, scope, source, evidence, interval, status, provenance, verification and retention, and the read side of the ledger port. No transfer or trade operation exists.

Catalog capability: `finance-ledger`. Not published (`publish = false`, version `0.1.1`).

## What it owns

- The six finance record types in minor units with a currency (no floating point), each with a `Meta`; an account is an opaque handle plus a label.
- `select`: the one place a read is decided. Deny wins; a record of an ungranted book is dropped; a refusal for an unauthorised subject is the same `LedgerError::NotFound` as a missing one; a model caller gets `Fact`s, never a record.
- Reuses `rightkit-profile` switches and the Money area's sensitivity floor; keeps no store and no second switch.

- DOM-3: `stage_csv` and `stage_ofx` with `Staging::publish` (deduplicated, pending replaced by posted), `cash_flow`, `budget_variance`, `bills_due`, `liabilities`, `account_totals`, `subscriptions`, `CoOwnerAuthority`, `erase` with `Purge` and `Tombstone`, `select_audited`, and the egress gate `decide` and `choose_route`. All non-read verbs are human-only; none pays, transfers or trades.
- DOM-4: `Link` (read-only, one namespace, subject, book and chosen accounts), `read_only_scopes`, `Vault` and `Secret`, `HostedDeclaration`, `Link::plan_sync` with `publish_sync` (no double counting), `Link::verify_webhook`, `Link::disconnect` with `PurgeOffer`, and `ConnectAuditRow`. No network, no store, no environment. Nothing pays, transfers or trades.

A read grant is not a mandate: no transfer, payment or trade operation exists.

## Cargo features

None. The crate has no `[features]` table.

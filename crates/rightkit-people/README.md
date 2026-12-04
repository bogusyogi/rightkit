# rightkit-people

People and households for an assistant: person, human principal, household, membership, delegation, emergency-access and share-grant records, the authentication context every read and write takes, and the checks that decide them. Typed refusals collapse to not-found for outsiders.

Catalog capability: `people-households`. Not published (`publish = false`, version `0.1.1`).

## What it owns

- Records for person, human principal, household, membership, delegation, emergency access and share grant, and the checks that decide them.
- `AuthContext`: built by the host from the authenticated transport and never deserialised, so a person id inside a model's arguments never becomes one.
- Deny wins: a caller with no standing gets `Refusal::NotFound`, the same answer as for a missing record.
- Reuses `rightkit-profile` areas, sensitivity floors and switches; stores no profile value and no second fact store.
- Invites (single-use, bound to the verified recipient), key custody records (where a key lives, never the key), revocation and hand-over effects, audit views scoped to the requester.

Do not use it to store values: they live in the Membrane's partitions.

## Cargo features

None. The crate has no `[features]` table.

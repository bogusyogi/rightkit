# Changelog

## 0.1.1

- **Fixed:** a second document under a `plan_id` that had landed answered `already_applied` and applied nothing. It is refused as `plan_id_conflict` (`LedgerError::PlanIdConflict`). Not compiled.
- **Fixed:** rolling back a plan could undo the user's own edits: only revision numbers were compared, and an undo followed by edits reuses them. Each revision's result hash is compared now. Not compiled. (RightKit audit r12 V3)

## 0.1.0

- Additive, moved from a host (feature `engine-commands`): `listing::m_editplan_list`, the stored `analysis/editplan-*.json` plans with every item and take mapped to output time. Not compiled.

- New crate, moved from a host's decision ledger and engine commands. The files it reads and writes are unchanged. Written, not compiled.
- Not moved: rebasing onto a newer head and named ops resolved by the host, which no host reached; ledger query and export, which had no caller.

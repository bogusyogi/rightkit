# Changelog

## 0.1.0

- Additive, moved from a host (feature `engine-commands`): `listing::m_editplan_list`, the stored `analysis/editplan-*.json` plans with every item and take mapped to output time. Not compiled.

- New crate, moved from a host's decision ledger and engine commands. The files it reads and writes are unchanged. Written, not compiled.
- Not moved: rebasing onto a newer head and named ops resolved by the host, which no host reached; ledger query and export, which had no caller.

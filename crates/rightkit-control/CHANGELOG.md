# Changelog

## 0.4.0

- A new crate under an old name. Versions 0.1.1 to 0.3.0 were the desktop input crate, since moved to `rightkit-qa-driver` and `rightkit-automation`; none of that code is here.
- The owner pass (ADR-0005 revision 6): `pass::PassRecord` (schema `rightkit.owner-pass/1`), `pass::verify` and `pass::verify_with_keys` (ECDSA P-256 with `ring`, signature checked before the record is parsed), `pass::OWNER_KEYS` (the Dell's security-chip key), `pass::machine_facts` and `pass::pass_path` (Windows; `Missing` and `None` elsewhere).
- The control service and its two doors are not in this version.

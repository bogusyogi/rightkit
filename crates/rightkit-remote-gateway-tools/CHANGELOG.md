# Changelog

## 0.1.2

- Windows: the Trash operation uses `rightkit_fs::move_to_trash`, not the `trash` crate. An item on a network or removable drive, or one the Recycle Bin cannot take, is now refused (`trash_failed`).

## 0.1.1

- `audit::ActivityFile`, `record` and `record_args` return an error when the Activity line cannot be written; uses rightkit-owner-approvals 0.1.8 (bogusyogi/prana#654).

## 0.1.0

- Split from `rightkit-remote-gateway` 0.4.0: settings, owner settings, the protected store, approvals, unlock, the activity trail, folder confinement and the files, terminal, process, screen, app, media and clipboard tools. Not compiled.

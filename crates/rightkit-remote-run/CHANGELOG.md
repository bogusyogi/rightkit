# Changelog

## 0.1.0

- Security (feature `engine`): a peer job's reads of a registered checkout could start a program its git config names. They now start none; `fetch`, `checkout` and `branch` still run as before. Not compiled.
- `peer::{release_plan, ReleasePolicy, tool_path, installed_app, targets_app}`: the release job policy, from the app. Written, not compiled.
- Feature `engine`, from Prana: `owner::OwnerRuns` over an `OwnerHost`, `peer::PeerRuns` over a `PeerHost`, `Via` and `stop_tree`. Approval and grant decisions are the host's. Written, not compiled.
- New: `plain_arg`, `branch_ok`, `is_commit_sha`, `repo_slug`, `shows_as_written`, `argument_shows_as_written`, `bound_digest`, `chunk`, `read_from`. Not compiled here.
- `check_out_exact`, `Checkout`: a clone left at one commit of an origin branch without discarding anything. Not compiled here.

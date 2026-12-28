# Changelog

## 0.2.0

- **Breaking (feature `engine`):** the release job family no longer names `right-release`, which is gone. A peer job may run `gate preflight`, `gate build` (also `--to package`) and `right-package --app APP --out FOLDER [--check] right-package.json`. Every path of a package job stays in the checkout, a link included, and its commit is the job's own. The tools that upload or publish are refused, as are `install-app`, `qa` and `ship`. Removed: `NodePackage`, `Plan::package`, `ReleasePolicy::own_repos` and `ReleasePolicy::own_app`. Added: `JobSite::commit`.

## 0.1.0

- Fixed: a job with fewer than two argv entries is refused, not a panic. Not compiled.
- Changed: the runner is copied as a stream, not read into memory. Not compiled.
- Fixed, not compiled: a package's program must lie inside the package.
- Additive, moved from a host, not compiled (feature `engine`): `route_by_tool`, peer or owner engine by the request's `tool`.
- Fixed (feature `engine`): a peer job's `fetch` kept only the user's general credential helpers, so a private HTTPS fetch failed where the login comes from a helper for one address (as `gh auth setup-git` sets up) or from the one Apple's git ships with. All of the user's helpers are now used, in their order. Not compiled.
- Security (feature `engine`): a `.git/FETCH_HEAD` planted as a link could have a peer job's `fetch` overwrite the file it names. The fetch no longer writes `FETCH_HEAD`. Not compiled.
- Security (feature `engine`): a peer job's reads of a registered checkout could start a program its git config names. They now start none. Not compiled.
- **Security, breaking (feature `engine`):** a peer job's `fetch`, `checkout` and `branch` ran what the checkout's git config names, with the user's rights. `checkout` and `branch` now run sandboxed (`rightkit-sandbox`), so they write only in the checkout and have no network: a Git LFS file that is not yet downloaded, or a missing object of a partial clone, fails the job, as does Linux without Landlock. `fetch` runs with hooks off and the user's own ssh command and credential helpers; the checkout's own such settings are ignored. A checkout whose config sets a credential helper for one address or an `http` cookie or key-engine setting, or whose `.git` is not a folder, is refused. Not compiled.
- `peer::{release_plan, ReleasePolicy, tool_path, installed_app, targets_app}`: the release job policy, from the app. Written, not compiled.
- Feature `engine`, from Prana: `owner::OwnerRuns` over an `OwnerHost`, `peer::PeerRuns` over a `PeerHost`, `Via` and `stop_tree`. Approval and grant decisions are the host's. Written, not compiled.
- New: `plain_arg`, `branch_ok`, `is_commit_sha`, `repo_slug`, `shows_as_written`, `argument_shows_as_written`, `bound_digest`, `chunk`, `read_from`. Not compiled here.
- `check_out_exact`, `Checkout`: a clone left at one commit of an origin branch without discarding anything. Not compiled here.
- Security (feature `engine`): a detached job's description file is readable by its owner only. Not compiled.
- Stopping a running app checks for its exit once a second instead of four times a second. Not compiled.

# right-publish

Puts RightKit's own crates on crates.io and its packages on npm, from a commit on `origin/main` that Gate has passed. It also makes the tag that releases RightKitSwift.

```
right-publish crates --commit SHA [--check] [--resume] rightkit-NAME...
right-publish claim --commit SHA [--check] rightkit-NAME...
right-publish npm --commit SHA [--check] [--tag TAG] @rightkit/NAME
right-publish swift digest --commit SHA
```

- It packs the commit's own files. The checkout is never read, so an edit there cannot reach a customer.
- An npm package whose files a compiler makes says `"rightkit": { "packedBy": "gate" }` in its `package.json`. The tool then publishes the archive that Gate's `package` step stored for this commit, and refuses it when its SHA-256 differs. Run `gate build . --to package --commit SHA --workspace NAME` first.
- Every crate is checked before the first upload. Up to three independent crates publish at once, each with its own Cargo target directory. Dependents wait for registry checksum verification. Workers share rate-limit waits. On failure, active uploads finish before the command reports what to resume.
- crates.io takes about one new version a minute. The tool waits when it is told to.
- It refuses a unit that `ci/known-red.json` names, and any file that is or holds a key or a token: a crate's own files, and the packed npm archive. A reviewed test value is admitted by a record in `.rightkit/secret-scan-records.json`.
- Some tests skip when a model or tool is missing, and still pass. It refuses a crate that `ci/asset-gated.json` lists for that, unless `--without-assets NAME,...` names it.
- It refuses crates while an entry in either list has no match in the other, or while `deny.toml` ignores a security advisory that `.rightkit/advisory-exceptions.json` does not explain, whose review date has passed, or whose crate has a version or a user in `Cargo.lock` that the review does not name.
- `claim` puts a new crate name on crates.io as `0.0.1`, in whatever state its code is, because crates.io takes one new name per ten minutes ([docs/CI.md](../docs/CI.md), "New names go out first"). It asks only whether the name is new: no Gate pass, no test, no place on `main`; the commit must be on some branch of `origin`. The code goes out without its dependencies. A name that is taken is left alone. It still refuses a secret, a crate with `publish = false`, and one without any code.
- `--check` does every check and publishes nothing. `--resume` leaves crates alone that are already live, to finish a run that stopped.
- A pre-release npm package needs its own `--tag`, never `latest`.
- On the Mac the tokens come from the keychain; on Windows from the account's own `cargo login` and `npm login`. No token is printed.

## RightKitSwift

A Swift release is one tag on GitHub, and it cannot be taken back. Make it on the Mac: `right-publish swift publish --commit SHA`; with `--check` it does everything but the tag. In a checkout of its own at that commit it runs every guard, preflight, the builds and tests of the workflow, and every guard again.

GitHub can do the same: `gh workflow run publish-swift.yml -f version=X.Y.Z -f commit=SHA`, a dry run unless you add `-f dry_run=false`. It needs a free Mac at GitHub.

- The workflow runs `right-publish swift verify`, builds and tests the package, then runs `right-publish swift tag` in a second job that needs the `release` environment. Those two commands run nowhere else.
- All of them check: `main` and the commit; a clean checkout of this repository; `VERSION`; a dated changelog heading; that the two `Package.swift` files match; that the tag is free; and the reviewer's approval.
- The approval is an entry in `ci/approved-artifacts.json`. Its `sha256` is what `right-publish swift digest` prints for the reviewed commit.

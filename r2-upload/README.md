# right-upload

Puts one packaged Mac or Windows release on R2 and registers it with the update service.

```
right-upload --tier patch|update SEALED-FOLDER            reads only: says what it would upload
right-upload --tier patch|update --apply SEALED-FOLDER    uploads and registers
right-upload --tier patch|update --plan SEALED-FOLDER     no network, no credentials: the plan alone
```

It reads the sealed folder (`release-manifest.json` and the files next to it) and nothing else: no app config, repository, Gate or QA report.
The one thing it checks about the app is that no QA code is inside. It opens disk images, installers and archives to look, and refuses one it
cannot open. 7-Zip must be installed.

It runs the same on macOS, Windows and Linux. In CI the tokens come from secrets, as `CLOUDFLARE_API_TOKEN` and `RIGHTAPPS_RELEASE_TOKEN`;
on a Mac or Windows machine from the keychain or the RightKit credentials folder.

After a failure, run the same command again: it skips what is already right. A version that is live is never replaced, and an older one never
goes over a newer one.

Out of scope, for good: building, Gate results, ownership, signing and notarization. Signing belongs to packaging, which comes before this.

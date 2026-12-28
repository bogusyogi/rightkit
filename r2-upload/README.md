# right-upload

Puts one packaged Mac or Windows release on R2 and registers it with the update service, or puts a public app on GitHub Releases.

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

## GitHub Releases

A public app says so in `right-package.json`, and then needs neither R2 nor the update service:

```json
"provider": "github-releases",
"repository": "Orthic-Labs/viewright"
```

Its tier is `patch`, because everything there is public. The files go into the release `v<version>`, with a `latest.json` that installed apps
read at `https://github.com/<repository>/releases/latest/download/latest.json`. The release stays a draft, which customers do not see, until
every system in `right-package.json` is in it: run the tool on the Mac and on the Windows machine, in any order, and the second one makes it
public. It uses the machine's `gh` sign-in; a CI job sets `GH_TOKEN`.

Out of scope, for good: building, Gate results, ownership, signing and notarization. Signing belongs to packaging, which comes before this.

# right-package

Turns a built Mac or Windows app into the sealed folder that `right-upload` reads. It builds nothing and uploads nothing.

```
right-package --app BUILT.app --commit SHA --out FOLDER --check right-package.json    says whether it could start
right-package --app BUILT.app --commit SHA --out FOLDER right-package.json
```

`BUILT.app` is a Mac app; on Windows give the built `.exe`.

On a Mac it signs a copy of the app from the inside out, has Apple notarize the app and the disk image, makes the updater archive and its
signature, and checks that signature with the key inside the app, as an installed app will. Everything that can be checked in seconds is
checked before the first signature. `FOLDER` appears only when the package is complete.

The version, name, processor types and updater key are read from the app. `right-package.json` holds what the app cannot say:

```json
{
  "app": "heardright",
  "provider": "r2-rightapps",
  "mac": {
    "installer": "HeardRight_aarch64.dmg",
    "updater": "HeardRight_aarch64.app.tar.gz",
    "background": "src-tauri/dmg/background.tiff",
    "entitlements": { ".": "src-tauri/entitlements.plist" },
    "identifiers": { "Contents/MacOS/heardright-engine": "app.heardright.engine" },
    "hashLists": ["Contents/Resources/resources/runtime/manifest.json"]
  },
  "windows": {
    "installer": "HeardRight_x64-setup.exe",
    "project": "."
  }
}
```

`hashLists` are files in which the app looks up the hashes of its own libraries. Signing changes a library, so each list is checked before
signing and written again after it.

The Windows installer template and its shared hooks are inside the tool (`pack/templates`). An app sets no `template`, and its own hooks file
includes the shared ones as `!include "$%RIGHT_PACKAGE_TEMPLATES%\nsis-app-hooks.nsh"`.

On Windows, Tauri makes the installer in `project`, the folder that holds `tauri.conf.json` or `src-tauri/tauri.conf.json`, which must be at the commit the program was built
from. Tauri has the program, its sidecars, the uninstaller and the installer signed by `right-package sign FILE`. A sidecar that is not signed
yet is signed where it is. The tool then checks that the uninstaller was signed, and that the program inside the installer is ours. The
Azure signing account comes from the `AZURE_*` variables. The updater key is in the Credential Manager, which Windows does not open over SSH.

On a Mac the certificate, Apple sign-in (`apple-dev-notary`) and updater key come from the keychain. A CI job adds the certificate to a
keychain and sets `APPLE_API_KEY_PATH`, `APPLE_API_KEY`, `APPLE_API_ISSUER` and `TAURI_SIGNING_PRIVATE_KEY` from secrets.

# In CI

`.github/workflows/release-app.yml` runs both tools on a Mac and a Windows runner. It compiles no app: build it anywhere, Linux included, and
put the result in the app's repository as a draft release:

```sh
tar -czf built-mac.tar.gz HeardRight.app
gh release create "built-$COMMIT" --draft --target "$COMMIT" built-mac.tar.gz
```

`built-windows.tar.gz` holds the `.exe` at the top, and the sidecars and other built files at their places in the repository. Then start
`release-app` with the app, the commit and the tier. It is a dry run unless `upload` is on.

The app's repository needs `right-package.json` at that commit. RightKit's `release` environment needs:

| Secret | What it is |
|---|---|
| `APPLE_CERTIFICATE_BASE64`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_KEYCHAIN_PASSWORD` | the Developer ID certificate |
| `APPLE_API_KEY`, `APPLE_API_KEY_BASE64`, `APPLE_API_ISSUER` | Apple's notary |
| `TAURI_SIGNING_PRIVATE_KEY`, and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` if the key has one | the updater key |
| `CLOUDFLARE_API_TOKEN` | R2 |
| `RIGHTAPPS_RELEASE_TOKEN` | the update service |
| `APP_REPO_TOKEN` | reads the app's repository and its draft releases |

and these variables, which are not secret: `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, `AZURE_ARTIFACT_SIGNING_ACCOUNT`,
`AZURE_ARTIFACT_SIGNING_ENDPOINT`, `AZURE_ARTIFACT_SIGNING_PROFILE`. No Azure key is stored: the Entra app `AZURE_CLIENT_ID` needs a federated
credential for this repository's `release` environment.

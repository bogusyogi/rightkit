# right-upload

Puts one packaged Mac or Windows release on R2 and registers it with the update service, or puts a public app on GitHub Releases.

```
right-upload --tier patch|update SEALED-FOLDER            reads only: says what it would upload
right-upload --tier patch|update --apply SEALED-FOLDER    uploads and registers
right-upload --tier patch|update --plan SEALED-FOLDER     no network, no credentials: the plan alone
```

It reads the sealed folder (`release-manifest.json` and the files next to it) and nothing else: no app config, repository, Gate or QA report.
The one thing it checks about the app is that no QA code is inside: neither the marks QA code carries nor the source path of a RightKit QA package
(`rightkit-qa*`, `rightkit-control`, `qa/go`), which a compiler leaves in the program. It opens disk images, installers and archives to look, and refuses one it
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

## Programs that are in no app

```
right-package sign PROGRAM...        on a Mac: Developer ID, hardened runtime, timestamp; on Windows: Azure. Signs in place and reads it back
right-package notarize PROGRAM...    on a Mac: one request to Apple for all of them, and waits for the answer
```

Apple's answer cannot be stapled to a program that is in no app: a Mac asks Apple when it opens one.

## Rust licence notices

```
right-package notices [--check] right-notices.json    writes the app's page of Rust licences; --check only compares it
```

It runs `cargo-about` offline on the locked crates, so run `gate fetch` first when a crate is new. Afterwards run `legal-snapshot`, which
puts the page's hash in the manifest. The settings file sits beside `right-package.json`:

```json
{
  "product": "ViewRight",
  "output": "legal/THIRD_PARTY_RUST_LICENSES.html",
  "template": "legal/rust-licenses.hbs",
  "config": "about.toml",
  "manifests": [{ "path": "src-tauri/Cargo.toml" }]
}
```

With more than one manifest each needs a `label`, the heading of its part, and may name its own `config`. `features` or `allFeatures` say
which features the app is built with.

## Windows packages (MSIX)

For an app that Tauri does not package, such as a Swift one. On Windows:

```
right-package msix --from FOLDER --out FOLDER right-msix.json               signs, packs and signs the package
right-package msix --unsigned --from FOLDER --out FOLDER right-msix.json    makes it to be signed later; Windows does not install it
right-package msix --repair-guard FILE                                      the script that finishes an interrupted update
```

It takes the files in `--from`, adds the libraries they need from `searchDirs`, and refuses a library it finds nowhere, a program for another
processor, a console program and QA code. `--out` then holds the `.msix`, the `.appinstaller` through which Windows updates the app, and
`msix-seal.json` with the hash of every file. `settings` in `msix/msix_test.go` shows the settings.

# right-direct

Makes a release that people install from GitHub with one command, such as Gate's. It uploads nothing.

```
right-direct make --commit SHA --version X.Y.Z --native FOLDER --out FOLDER right-direct.json    on Windows
right-direct sign --key-stdin --out FOLDER right-direct.json                                     on a Mac
```

1. Sign the Mac programs with `right-package sign`, and `gate.exe` on Windows. `notarize` can run beside the next steps.
2. `make` reads `FOLDER/<target>/`, where a target is such as `macos-arm64`. It refuses a missing, unsigned or QA program, then writes the
   archives, `checksums.json`, `release-manifest.json`, its signed Windows catalog, `install.sh` and `install.ps1`.
3. `sign` checks every file against the manifest, and the Mac programs with `codesign`. Then it writes `release-manifest.sig`. The private
   key comes in on standard input and goes nowhere else.
4. Wait for Apple's yes, then upload every file in the folder.

`testdata/right-direct.json` in `direct` shows the settings; all are required.

The manifest and the installers are the ones published with Gate 0.6.39, to the byte: saved installers read them, so a test compares them.
`install.ps1` accepts only the certificate that signed its own release, so it is made anew each time. Each archive has a provenance and an SBOM
file because the installers stop without them. They name the archive, its hash and the commit; they do not list the modules inside.

# right-listings

Writes the files by which Homebrew and winget install a public release from GitHub. It uploads nothing.

```
right-listings --version X.Y.Z --out FOLDER right-listings.json
```

It asks GitHub for the release `v<version>`, which must be public, and takes each file's hash from there. `FOLDER/homebrew` is laid out as a tap
repository and `FOLDER/winget` as `microsoft/winget-pkgs`. `listings/testdata/right-listings.json` shows the settings. `cask`, `formula` and
`winget` may each be left out:

- `cask` is a Mac app with its own updater, so Homebrew leaves updates to the app. `programs` are command-line programs in the app's
  `Contents/MacOS` that Homebrew puts on the PATH.
- `formula` is a command-line tool for Mac and Linux. Homebrew enters the archive's folder when the archive holds only that one, and `program`
  is the path from there.
- `winget` is a setup file of Tauri's, installed for one person. winget does not put a program inside the app on the PATH: the setup must.

# Open apps

Every public app installs and updates the same way:

- **Source.** Its GitHub release `v<version>` holds the `.dmg`, the `.app.tar.gz`, the `-setup.exe` and `latest.json`, which carries the
  signatures. It is a draft until every system is in it. GitHub gives each file's hash, so there is no `SHA256SUMS`.
- **Install.** The release itself, a Homebrew cask and winget. A command-line tool has a Homebrew formula, and on Windows its own
  `install.ps1`; it keeps its own release route. Scoop is not used.
- **Update.** In the app, from `https://github.com/<repository>/releases/latest/download/latest.json`: `GitHubUpdates` of `rightkit-tauri-shell`,
  or the endpoint in `tauri.conf.json` for an app that uses Tauri's updater directly.
- **CI.** The app's `build-release.yml` builds only what ships and puts it in the draft `built-<commit>`. RightKit's `release-app.yml` signs,
  packs and uploads it. `right-listings` then writes the Homebrew and winget files.

A private app stays on R2.

# In CI

`.github/workflows/release-app.yml` runs both tools on a Mac and a Windows runner. It compiles no app: build it anywhere, Linux included, and
put the result in the app's repository as a draft release:

```sh
tar -czf built-mac.tar.gz HeardRight.app
gh release create "built-$COMMIT" --draft --target "$COMMIT" built-mac.tar.gz
```

`built-windows.tar.gz` holds the `.exe` at the top, and the sidecars and other built files at their places in the repository. Then start
`release-app` with the app, the commit, the tier and each archive's SHA-256 (`mac_sha256`, `windows_sha256`; take it with `sha256sum` where the
archive was made). The release must still be a draft that targets the commit. On Windows the job uses a pinned Tauri CLI, not the app's, and
runs none of the `beforeBuildCommand` or `beforeBundleCommand` settings. It is a dry run unless `upload` is on.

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

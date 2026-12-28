# right-testflight

Archives an iPhone app with Xcode, and puts the result on TestFlight. The two are separate commands.

```
right-testflight --commit SHA --out FOLDER right-testflight.json    archives and checks the app; sends nothing
right-testflight FOLDER                                             says what it would send
right-testflight --apply FOLDER                                     sends it
```

The app's Rust library must be in place already: build it with `right-xcframework` in the app's Gate package step.

Archiving needs the project at that commit with nothing changed. The build number is the minute in UTC. The finished app is refused when it
has QA code inside, lets a debugger attach, uses test push notifications, has an extension with another version, or is not signed for the App
Store.

Sending waits until Apple has processed the build, gives it to the groups and, if asked, requests the review that outside testers need. After
a failure, run the same command again: what is done is not done twice.

The App Store Connect key comes from the login keychain (`rightkit-asc-api-key`, `rightkit-asc-key-id`, `rightkit-asc-issuer-id`) and is
never written to disk. Over SSH that keychain is locked.

```json
{
  "project": "App.xcodeproj",
  "projectSpec": "project.yml",
  "scheme": "App",
  "team": "TEAMID",
  "bundleId": "app.example.ios",
  "fromEnv": ["MODEL_URL"],
  "info": { "ITSAppUsesNonExemptEncryption": false },
  "swiftPackage": "Package.resolved",
  "swiftMacros": { "swift-dependencies": "COMMIT" },
  "groups": ["Internal"],
  "betaReview": true
}
```

`projectSpec` is for `xcodegen`. `fromEnv` names build settings that come from the environment variable of the same name. `swiftMacros` names
the packages whose macros may run, each at one commit. `groups` may be `["*"]` for all of them. Only `project`, `scheme`, `team`, `bundleId`
and `groups` are required.

# The Node release tool (history)

These documents describe `packages/release` (`@rightkit/release`), which left this repository in December 2026 (bogusyogi/rightkit#2960). Paths in them are as they were. The published npm versions still work for an app that has not switched yet.

What replaced it:

| Work | Tool |
| --- | --- |
| Put engines, runtimes and libraries beside the app | [`right-stage`](../../../right-stage/README.md) |
| Sign, package, notarize and upload an app | [`right-package` and `right-upload`](../../../r2-upload/README.md) |
| Linux programs | [`right-linux`](../../../right-linux/README.md) |
| TestFlight | [`right-testflight`](../../../right-testflight/README.md) |
| XCFrameworks for Swift packages | [`right-xcframework`](../../../right-xcframework/README.md) |
| Publish a crate or npm package | [`right-publish`](../../../right-publish/README.md) |
| Checks, compiles and tests | `gate` ([CI.md](../../CI.md)) |

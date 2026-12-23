# rightkit-mesh-ffi

The C ABI (`rkmesh_*`, `include/rightkit_mesh_ffi.h`) over `rightkit-mesh` for a phone: the joiner
side of short-code pairing (QR, then an 8-digit code, then owner approval), sessions, and one
request per stream. Handed over from Pulse (bogusyogi/rightkit#786); not published (`publish = false`).

- `ios-netwatch/`: RightKit's own implementation of the slice of `netwatch` 0.19.3 that iroh,
  iroh-relay and portmapper call, because upstream does not build for iOS. Wired by
  `[patch.crates-io]` in this crate's workspace only; desktop builds keep upstream.
- RightKitSwift product `RightKitMeshLink`: the Swift side (`swift/RightKitSwift/docs/MeshLink.md`). Its copy of the header (`Sources/CRightKitMeshFFI/include`) changes with `include/`.
- `android/meshlink/`: not in this repository yet. The Kotlin module over the same ABI (JNA) needs a committed `gradle.lockfile` (Gradle dependency locking, class A `gradle-lock`), which only `./gradlew dependencies --write-locks` on a host with the Android SDK can produce; it is kept at bogusyogi/pulse `main` 9369a0108 until then (rightkit#786).

## Linking into a host

The host keeps a static library crate of its own, as a workspace apart from its desktop workspace:

```toml
[lib]
name = "host_mesh_ffi"            # not rightkit_mesh_ffi
crate-type = ["staticlib", "rlib"]

[dependencies]
rightkit-mesh-ffi = { git = "https://github.com/bogusyogi/rightkit", tag = "<tag>" }

[patch.crates-io]
netwatch = { git = "https://github.com/bogusyogi/rightkit", tag = "<tag>" }
```

Its `src/lib.rs` is `pub use rightkit_mesh_ffi::*;`. It takes `RightKitMeshLink` from the same tag and stages the library:

```sh
right-release stage-xcframework --crate <dir> --targets aarch64-apple-ios,aarch64-apple-ios-sim \
  --require-symbol rkmesh_start --out <path>/RightKitMeshFFI.xcframework
```

The app target links that framework, not embedded. There is no Intel simulator slice.

## Building here

This crate is its own cargo workspace; build from this directory. Phone builds turn
`rightkit-mesh`'s `fast-apple-datapath` feature off (private syscalls fail App Store review).

Wire constants that still carry the product name, on purpose: `pulse/link/1` and the
`pulse-link/*` domain strings (byte for byte with the desktop pairing). Renaming any of them is a
versioned protocol change on both ends.

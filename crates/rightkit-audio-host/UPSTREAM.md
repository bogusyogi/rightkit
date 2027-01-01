# Upstream

- Name: `cpal`
- Version: 0.18.2 (the released crate from crates.io)
- Repository: https://github.com/RustAudio/cpal
- Commit (from the released crate's VCS info file): `e1612d5d98152f8dc2a62e1b51ef7cbf4f7f26b7`
- Licence: Apache-2.0 (`LICENSE`, copied unchanged; upstream ships no `NOTICE` file)
- Update owner: RightKit merger chat

## What RightKit uses

`rightkit-audio` (`crates/rightkit-audio/src`) is the only direct user. These paths must keep cpal's names and signatures, so that switching is a rename of the dependency.

- Functions: `default_host`
- Types: `Device`, `Stream`, `StreamConfig`, `SupportedStreamConfig`, `StreamInstant`, `SampleFormat`, `OutputCallbackInfo`, `I24`, `U24`, `DeviceDescription`, `DeviceType`, `InterfaceType`, `Error`, `ErrorKind`
- Traits: `traits::DeviceTrait`, `traits::HostTrait`, `traits::StreamTrait`, `Sample`, `FromSample`, `SizedSample`
- `ErrorKind` variants: `BackendError`, `DeviceBusy`, `DeviceChanged`, `DeviceNotAvailable`, `HostUnavailable`, `InvalidInput`, `Other`, `PermissionDenied`, `RealtimeDenied`, `ResourceExhausted`, `StreamInvalidated`, `UnsupportedConfig`, `UnsupportedOperation`, `Xrun`

`rightkit-tts` has no `cpal::` path; it reaches audio through `rightkit-audio` (its `playback` feature).

## Removed

- Hosts: ASIO, JACK, PipeWire, PulseAudio, AAudio (Android), CoreAudio for iOS/tvOS/visionOS, WebAudio, AudioWorklet (wasm), the custom host and the null host.
- All features: `asio`, `audioworklet`, `custom`, `jack`, `pipewire`, `pulseaudio`, `realtime`, `realtime-dbus`, `wasm-bindgen`. None was on by default and no RightKit crate turns one on.
- The build script (ASIO detection only), `examples/`, their dev-dependencies, CI files and upstream's project documents.

## Changed

- Package and library name.
- `cfg` predicates simplified for the remaining targets. `target_vendor = "apple"` is now `target_os = "macos"`.
- A target other than Windows, macOS, Linux, DragonFly, FreeBSD or NetBSD is a `compile_error!`. Upstream gave it a host that finds no device.
- `windows` comes from the RightKit workspace (0.62) with upstream's features added.
- Doc comments and doc examples name `rightkit_audio_host`; mentions of removed hosts were edited only in part.
- Upstream's lint waivers are removed and their causes fixed: items used on only some systems are `cfg`-gated to them; the unused `AudioObjectPropertyListener::remove` and unused WASAPI re-exports are deleted; `Data::is_empty` is added; the two CoreAudio scope checks are `if` instead of `match`; the ALSA timestamp conversion widens through `i128`; the unreachable `_` arm of device equality is gone.
- Runtime names are unchanged: thread names (`cpal_alsa_in` and others) and the macOS loopback device identifier.

Apart from the lint fixes above, the code for Windows, macOS and Linux with default features is upstream's.

## Lint waivers kept from upstream

None.

## Linux

Kept. RightKit CI builds `rightkit-audio` on Linux (it installs `libasound2-dev`) and Linux users build it there.

## Before the consumer switches

- `rightkit-audio` has Android code paths (`src/capture/android.rs`) that expect cpal's AAudio host. No RightKit workflow or app lock seen on 1 January 2027 built `rightkit-audio` for Android, but after the switch an Android build of it would fail. Restore `host/aaudio` from upstream first if Android capture is wanted.
- HeardRight's `src-tauri` depends on `rightkit-audio` with `capture` and also has an iOS entry point (`tauri.ios.conf.json`). If that iOS build is still wanted, restore CoreAudio's `ios` module from upstream first.

# Changelog

## 0.1.0
- `handle_method` and `Hooks`: the wire methods' routing, param parsing, dry-run replies and cancellable job registration, moved from CutRight. Not compiled.
- `find_music` and `place_music`, an imported asset as the music bed, and `WireError` with `Error::wire`, moved from CutRight. `Error::bad` is public. Not compiled.
- First release: generate, assemble, recover, regenerate, asset library and silence cover over `rightkit-media-gen-client` and `rightkit-video-project`. A placement that failed is never retried by recovery, and a finished regeneration nobody applied is reported once and acknowledged. Not compiled.

# rightkit-audio-host

RightKit's trimmed copy of [cpal](https://github.com/RustAudio/cpal) 0.18.2: low-level audio input and output over WASAPI (Windows), CoreAudio (macOS) and ALSA (Linux and BSD). The library name is `rightkit_audio_host`; the items RightKit uses keep cpal's paths and signatures.

Early, in development.

Android, iOS, wasm, ASIO, JACK, PipeWire and PulseAudio hosts are removed; unsupported targets fail to compile. Origin, licence (Apache-2.0) and changes are in `UPSTREAM.md`.

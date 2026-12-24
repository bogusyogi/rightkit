# rightkit-transcribe

A media file to a `rightkit_transcript::Transcript`, for apps that edit or check recorded speech.

`transcribe(source, ffmpeg, &Options)` hashes the source, decodes its first audio stream to 16 kHz mono with the app's FFmpeg, finds speech (Silero, with an energy fallback that is reported), asks the shared speech service (HeardRight) for verbatim words, and returns the validated transcript with a `Report` of what ran.

**Use it** for one file at a time, when you need word timings and voice activity.

**Do not use it** to run a speech model: there is none here. With no speech service the call returns `TranscribeError::NoService`.

The app supplies its host role, request-id prefix, FFmpeg variants and language in `Options`, and words the `Event` values itself. On macOS and Windows the app ships ONNX Runtime with a `manifest.json` (`rightkit_onnx::bind_app_runtime`).

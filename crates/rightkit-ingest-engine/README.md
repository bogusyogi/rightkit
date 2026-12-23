# rightkit-ingest-engine

The engine process of a desktop app that turns links and files into a local library: web articles,
social posts and carousels, documents, images, audio and video. It owns the job queue, extraction,
the calls to speech and OCR, history, model store, iCloud sync worker, compatibility playback and a
headless `transcribe`, `extract` and `doctor` command line.

## Host contract

The crate names no product. The app's engine binary is one call:

```rust,ignore
fn main() {
    rightkit_ingest_engine::engine_main(my_host(), my_speech_role());
}
```

`my_host()` is a `rightkit_ingest_protocol::host::IngestHostConfig`. Its names are an installed
app's data: changing one looks like a lost library, licence or sync zone.

With no argument the process serves the line-delimited JSON protocol of `rightkit-ingest-protocol`
on stdio: stdout holds frames only.

# rightkit-ingest-protocol

What the shell and the engine process of a desktop ingestion app must agree on:

- the line-delimited JSON wire types (`EngineRequest`, `EngineEvent`, jobs, history, transcripts,
  settings, sync and playback replies);
- the one private data root (`app_data_root`), the settings reader and the file names of bundled
  tools;
- the licence record's location (`license`);
- `host`, the names the app supplies.

## Host contract

The crate names no product. Every process calls `host::install` with an `IngestHostConfig` before
anything else. `host::host` ends a process that did not: a guessed name would open another data
folder, licence or sync zone.

These names are an installed app's data. Changing one looks like a lost library, key or licence.

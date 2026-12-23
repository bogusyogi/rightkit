# Changelog

## 0.1.0 (unpublished)

- First release: the wire types, data root, settings reader and licence location shared by the shell and the engine process of a desktop ingestion app, over a host-supplied identity (`host::IngestHostConfig`).
- `host::IngestText`: the app supplies the sentences the user reads, with those of the media downloads (`rightkit_media_fetch::text::FetchText`), the engine process, iCloud sync, saved files, PDF and image jobs and the command line (`text`).
- The user's folders and credentials are refused until the process calls `use_real_user_folders` (an app's start) or `isolate_user_folders` (a test, with its own folder). No process is taken for a test by its path (#2740).

# Changelog

## 0.1.0

- Moved from a host: the notch app's settings (`PillSettings`, `RemoteSettings`, `HubSettings`, `ClipboardSettings`), the file's schema (`PillSettings::DOCUMENT`, `FILE`, `paths`), the persisted words, limits and rules, and the live copy (`Live`, `live_functions!`). The host gives its defaults and names through `Host`. `PillSettings` implements `rightkit_notch_ui::dock::DockSettings`. File format unchanged. Not compiled or run.

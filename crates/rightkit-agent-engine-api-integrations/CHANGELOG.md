# Changelog

## 0.2.0 (unpublished)

- **Breaking:** requires `rightkit-agent-config` 0.2 and `rightkit-agent-plugins` 0.2. The names a host sets are read from that copy; a host that sets them on `rightkit-agent-config` 0.1 gets the defaults.
- The marketplace file is never taken from the current directory or a relative path (rightkit#1517): new `configured_plugin_marketplace_path` returns `None` without a configured location, and `default_plugin_marketplace_path` then returns an empty path.
- Requires `rightkit-agent-config` 0.2.0.
- A provider extension file that cannot be read no longer stops the other provider extensions from loading. Not compiled.
- Plugin lists and plugin context skip hidden plugin folders and duplicate plugin ids the same way everywhere. Not compiled.
- A relative or empty plugin directory setting is ignored, so plugins are never read from the working directory. Not compiled.

## 0.1.6

- `plugin_manifest_json` (and with it `plugin_manifest_json_with_provenance`) adds `uiSlots`: the contributions the host may show, empty for a disabled plugin or invalid slot declarations. Requires rightkit-agent-plugins 0.1.4 for `PluginManifest::active_ui_contributions`.

## 0.1.5 (2026-11-16)

- Requires rightkit-agent-config 0.1.3. No behaviour change.

## 0.1.4

- The plugin directory variable is `<prefix>_PLUGIN_DIR` with the prefix of `rightkit_agent_config::env_prefix()` (default `RIGHTKIT`, so `RIGHTKIT_PLUGIN_DIR` unchanged; a host calls `rightkit_agent_config::set_env_prefix`). Requires the `rightkit-agent-config` release with `env_name`.

## 0.1.3

- Ships what changed after 0.1.2 was published under a new version, so the repository never differs from the published 0.1.2 (#1572). Dependency requirements: `rightkit-agent-config` 0.1 (new), `rightkit-app-settings` (dropped).
- The marketplace state root comes from `rightkit_agent_config::state_root()` (`rightkit-agent-config` 0.1, feature `host-env`) instead of `rightkit_app_settings::agent_config::state_root()`; same root, no public API change.

## 0.1.2

- Publishes the source changes made since 0.1.1 was published under the same version number (src/discovery.rs, src/plugin_manifest.rs).

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `coderight-api-integrations` (CodeRight).
- Synced with CodeRight: `discover_plugin_report` / `PluginDiscovery` / `BrokenPlugin` (one broken `plugin.json` no longer hides the others), `default_plugin_dir` fails instead of falling back to the working directory, and the plugin signature provenance module is removed.

//! AI assistant account management for Claude on the desktop.
//!
//! - [`desktop`]: Claude Desktop login slots (save, switch, restore), per-account instances started
//!   with their own data folder, chat moves between accounts, and the account watch.
//! - [`sync`]: chat sync and mirroring between Claude Desktop accounts, with backups and a registry.
//! - [`cli_accounts`]: one `CLAUDE_CONFIG_DIR` folder per command-line account.
//! - [`book`]: the account book, each account's last usage reading and the hub's Accounts list.
//! - [`switcher`]: the model of a Desktop account switcher card (slots, phases, list parsing).
//! - [`names`]: the names the owner gives each account, merged across devices.
//! - [`desktop_app`]: the installed Claude Desktop on Windows, read only: running, signed-in
//!   account, account folders and cached usage.
//! - [`desktop_roots`]: every Claude Desktop data folder on this computer.
//! - [`desktop_usage_cache`]: the usage responses Claude Desktop cached on Windows (Chromium
//!   block-file cache), dated and decoded.
//! - [`published_usage`]: the readings a local process publishes to a snapshot file, per provider
//!   and account.
//! - [`runs`]: listing with a bounded wait, the automatic sync and the sync across accounts.
//! - [`publisher_process`]: finding the running process that publishes that file.
//! - [`usage_live`]: the live usage poll loop, its readings and its saved state.
//! - [`usage_windows`]: provider usage responses (Claude and Codex) read into limit windows,
//!   with ISO-8601 times and sign-in token claims; pure, labels as [`usage_windows::WindowLabel`].
//!
//! State lives under the host app's state folder ([`rightkit_app_host::state_root`]); without one
//! the account features answer "unsupported". The app installs its host with
//! [`rightkit_app_host::install`].

pub mod account_match;
pub mod book;
pub mod cli;
pub mod cli_accounts;
pub mod desktop;
pub mod desktop_app;
pub mod desktop_roots;
pub mod desktop_usage_cache;
pub mod names;
pub mod profile_watch;
pub mod published_read;
pub mod published_usage;
pub mod publisher_process;
pub mod runs;
pub mod switcher;
pub mod switcher_card;
pub mod sync;
pub mod sync_card;
pub mod usage_live;
pub mod usage_windows;

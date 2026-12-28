//! The portable command launcher core: calculator and unit conversion ([`calc`]), user-made
//! items and snippets ([`config`]), word lookup ([`dictionary`]), currency and coin rates
//! ([`rates`]), notes ([`notes`]), custom shell commands ([`commands`]), the file index
//! ([`files`]), the rules of
//! search by meaning ([`meaning`]) and bounded JSON reading ([`json`]). The application supplies translation, HTTPS
//! and logging through [`host`]. The Windows panel that draws these is `rightkit-launcher-win`.

pub mod calc;
pub mod commands;
pub mod config;
pub mod dictionary;
pub mod editor;
pub mod files;
pub mod host;
pub mod input;
pub mod json;
pub mod meaning;
pub mod notes;
pub mod picks;
pub mod rank;
pub mod rates;
pub mod usage;

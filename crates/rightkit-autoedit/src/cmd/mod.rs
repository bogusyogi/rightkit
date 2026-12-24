//! Engine command modules for transcript-driven editing (feature `engine-commands`): `autoedit.*`,
//! `autonomy.*`, `rules.*`, `style.measure`, `mic.align`, `phrase.search`, `variants.*` and `retention.*`
//! (audience-retention feedback turned into reviewable timeline cuts). Each takes the JSON params of its method
//! (and the engine [`Env`](rightkit_engine_host::env::Env) where it needs one), and returns the JSON result. The
//! host engine routes method names to them.

pub mod autoedit;
pub mod autonomy;
pub mod beats;
pub mod mic;
pub mod retention;
pub mod rules;
pub mod search;
pub mod style;
pub mod variants;

//! The order path of the owner door without the door, for `live_window` alone. It compiles only with the
//! `live-window-test` feature, which no app turns on, and calls what a host holding the window can already call.
use super::{
    native,
    orders::{self, Out, ViewportCtx},
    viewport::ViewportCfg,
};
use serde_json::Value;
use std::time::{Duration, Instant};
use tauri::Wry;

pub use super::page::Page;

pub fn order(win: &Page<Wry>, method: &str, params: Value) -> Result<Value, String> {
    let vp = ViewportCtx {
        placement: Default::default(),
        cfg: ViewportCfg::default(),
    };
    let start = Instant::now();
    match orders::route(method, &params, win, "main", &vp, &|| start.elapsed()) {
        Ok(Out::Json(reply)) => Ok(reply),
        Ok(Out::Png(..)) => Err("the order answered with a picture".into()),
        Err(error) => Err(format!("{}: {}", error.code, error.message)),
    }
}

pub fn mute_tooltips() {
    native::mute_tooltips();
}

pub fn tooltips_shown(win: &Page<Wry>, soon: bool) -> usize {
    native::tooltips_shown(win, soon).unwrap_or(usize::MAX)
}

pub fn tooltip_panel_shows(win: &Page<Wry>) -> bool {
    native::tooltip_panel_shows(win).unwrap()
}

pub fn tooltip_state(win: &Page<Wry>) -> String {
    native::tooltip_state(win).unwrap_or_else(|error| error)
}

pub fn eval(win: &Page<Wry>, js: &str) -> Result<String, String> {
    native::eval_with_timeout(win, js, Duration::from_secs(20))
}

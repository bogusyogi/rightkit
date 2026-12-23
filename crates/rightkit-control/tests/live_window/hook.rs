//! The order path of the owner door without the door, for `live_window` alone. It lies outside `src`, so no published
//! copy of the crate holds it, and the feature that includes it cannot compile there.
use super::{
    native,
    orders::{self, Out, ViewportCtx},
    viewport::ViewportCfg,
};
use serde_json::Value;
use std::time::{Duration, Instant};
use tauri::{WebviewWindow, Wry};

pub fn order(win: &WebviewWindow<Wry>, method: &str, params: Value) -> Result<Value, String> {
    let vp = ViewportCtx {
        placement: Default::default(),
        cfg: ViewportCfg::default(),
    };
    let start = Instant::now();
    match orders::route(method, &params, win, "main", &vp, &|| start.elapsed()) {
        Ok(Out::Json(reply)) => Ok(reply),
        Ok(Out::Png(..)) => Err("the order answered with a picture".into()),
        Err(error) => Err(error.message.clone()),
    }
}

pub fn eval(win: &WebviewWindow<Wry>, js: &str) -> Result<String, String> {
    native::eval_with_timeout(win, js, Duration::from_secs(20))
}

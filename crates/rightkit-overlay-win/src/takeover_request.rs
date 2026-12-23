//! Reading the engine's takeover request and settling which part of the screen it lights: the
//! region it names, else the focused control of the app's front window, else that window, else
//! the whole primary screen. The host supplies the window queries.

use serde_json::Value;

use crate::takeover_layout::Px;

/// Where the lit rectangle came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetSource {
    Region,
    FocusedElement,
    FrontWindow,
    FullScreen,
}

impl TargetSource {
    pub fn name(self) -> &'static str {
        match self {
            Self::Region => "region",
            Self::FocusedElement => "focused-control",
            Self::FrontWindow => "front-window",
            Self::FullScreen => "full-screen",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TakeoverRequest {
    pub id: String,
    pub label: String,
    pub app: String,
    pub window: String,
    pub rect: Px,
    pub seconds_left: Option<u64>,
    pub source: TargetSource,
}

fn region_of(reply: &Value) -> Px {
    let region = if reply["region"].is_array() {
        let at = |n: usize| reply["region"][n].as_f64().unwrap_or(0.0);
        [at(0), at(1), at(2), at(3)]
    } else {
        let named = if reply["region"].is_object() {
            &reply["region"]
        } else {
            reply
        };
        let number = |key: &str| named[key].as_f64().unwrap_or(0.0);
        [number("x"), number("y"), number("w"), number("h")]
    };
    Px {
        l: region[0].floor() as i32,
        t: region[1].floor() as i32,
        r: (region[0] + region[2]).ceil() as i32,
        b: (region[1] + region[3]).ceil() as i32,
    }
}

/// The active request in `reply`, or `None` when there is none or nothing can be lit.
/// `front_window` is given the app name; `focused_control` the window it found and its
/// rectangle; `screen` gives the primary screen.
pub fn read<W: Copy>(
    reply: &Value,
    now_secs: u64,
    front_window: impl FnOnce(&str) -> Option<(Px, W)>,
    focused_control: impl FnOnce(W, Px) -> Option<Px>,
    screen: impl FnOnce() -> Px,
) -> Option<TakeoverRequest> {
    if reply["active"].as_bool() != Some(true) {
        return None;
    }
    let id = reply["id"].as_str()?;
    let mut rect = region_of(reply);
    let mut source = TargetSource::Region;
    let target = &reply["targetWindow"];
    let mut app = reply["app"].as_str().unwrap_or("").to_string();
    let window = target["window"]
        .as_str()
        .or_else(|| target["title"].as_str())
        .or_else(|| target.as_str())
        .unwrap_or("")
        .to_string();
    if app.is_empty() {
        app = target["app"].as_str().unwrap_or("").to_string();
    }
    if !rect.solid() {
        if let Some((front, handle)) = front_window(&app) {
            if let Some(control) = focused_control(handle, front) {
                rect = control;
                source = TargetSource::FocusedElement;
            } else {
                rect = front;
                source = TargetSource::FrontWindow;
            }
        } else {
            rect = screen();
            source = TargetSource::FullScreen;
            if !rect.solid() {
                return None;
            }
        }
    }
    let seconds_left = reply["secondsLeft"].as_u64().or_else(|| {
        let expires = reply["expires"].as_u64()?;
        Some(expires.saturating_sub(now_secs))
    });
    Some(TakeoverRequest {
        id: id.to_string(),
        label: reply["label"].as_str().unwrap_or("").to_string(),
        app,
        window,
        rect,
        seconds_left,
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SCREEN: Px = Px {
        l: 0,
        t: 0,
        r: 100,
        b: 50,
    };

    fn lit(reply: Value) -> Option<TakeoverRequest> {
        read(&reply, 10, |_| None::<(Px, ())>, |_, _| None, || SCREEN)
    }

    #[test]
    fn a_named_region_is_lit_and_an_empty_one_falls_back() {
        let named =
            lit(json!({"active": true, "id": "a", "region": [1.5, 2, 3, 4], "expires": 25}))
                .expect("request");
        assert_eq!(named.source, TargetSource::Region);
        assert_eq!((named.rect.l, named.rect.r), (1, 5));
        assert_eq!(named.seconds_left, Some(15));
        let whole = lit(json!({"active": true, "id": "a"})).expect("request");
        assert_eq!(whole.source, TargetSource::FullScreen);
        assert_eq!(lit(json!({"active": false, "id": "a"})), None);
    }
}

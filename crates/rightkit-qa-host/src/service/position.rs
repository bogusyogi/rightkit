//! `set_position`: moves a window and reports where it settled.
//!
//! Units are those of `set_viewport`: logical pixels (CSS pixels at 100% zoom). `x` and `y` are the
//! top-left corner of the window frame in desktop coordinates, each monitor's physical rectangle
//! divided by that monitor's scale factor.

use super::viewport::{PlacementGate, ViewportCfg};
use serde_json::{json, Value};
use std::time::Instant;

/// How much of the window's width and title bar stays on a monitor.
const GRIP_WIDTH: f64 = 64.0;
const GRIP_HEIGHT: f64 = 32.0;
const MAX_COORDINATE: i64 = 100_000;

/// One monitor's work area in logical pixels, with its scale factor.
#[derive(Clone, Copy, Debug)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

pub trait PositionWindow {
    /// The state that forbids a move (`maximised`, `fullscreen`, `minimised`), if any.
    fn blocked(&self) -> Result<Option<&'static str>, String>;
    fn monitors(&self) -> Result<Vec<Area>, String>;
    /// Width of the window frame.
    fn width(&self) -> Result<f64, String>;
    /// `scale` is that of the monitor the point was placed on.
    fn apply(&self, x: f64, y: f64, scale: f64) -> Result<(), String>;
    fn read(&self) -> Result<(f64, f64), String>;
}

pub fn position_of(params: &Value) -> Result<(i32, i32), String> {
    let coordinate = |key: &str| {
        params
            .get(key)
            .and_then(Value::as_i64)
            .filter(|n| (-MAX_COORDINATE..=MAX_COORDINATE).contains(n))
            .map(|n| n as i32)
            .ok_or_else(|| {
                format!("'{key}' must be an integer in -{MAX_COORDINATE}..={MAX_COORDINATE} logical pixels")
            })
    };
    Ok((coordinate("x")?, coordinate("y")?))
}

/// The point nearest `want` that leaves the title bar reachable on the monitor nearest to it,
/// and that monitor's scale.
fn place(want: (f64, f64), width: f64, areas: &[Area]) -> Option<((f64, f64), f64)> {
    let distance = |a: &Area| {
        let dx = (a.x - want.0).max(want.0 - (a.x + a.width)).max(0.0);
        let dy = (a.y - want.1).max(want.1 - (a.y + a.height)).max(0.0);
        dx * dx + dy * dy
    };
    let a = areas
        .iter()
        .filter(|a| a.width > 0.0 && a.height > 0.0)
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
    let grip = GRIP_WIDTH.min(width).min(a.width).max(0.0);
    let x = want.0.max(a.x + grip - width).min(a.x + a.width - grip);
    let y = want.1.min(a.y + a.height - GRIP_HEIGHT).max(a.y);
    Some(((x.round(), y.round()), a.scale))
}

#[derive(Debug, PartialEq)]
pub struct PositionOutcome {
    pub requested: (i32, i32),
    pub position: (i32, i32),
    pub settled: bool,
    /// The request would have left the window unreachable and was moved onto a monitor.
    pub clamped: bool,
    /// The window settled somewhere other than where it was put.
    pub refused: bool,
    pub placement_timed_out: bool,
}

impl PositionOutcome {
    pub fn to_json(&self) -> Value {
        let ok = self.settled && !self.refused && !self.placement_timed_out;
        let reason = if self.placement_timed_out {
            Some("placement timed out")
        } else if !self.settled {
            Some("unsettled")
        } else if self.refused {
            Some("the window system did not move the window there")
        } else if self.clamped {
            Some("clamped")
        } else {
            None
        };
        let mut v = json!({
            "ok": ok,
            "x": self.position.0,
            "y": self.position.1,
            "requestedX": self.requested.0,
            "requestedY": self.requested.1,
            "settled": self.settled,
            "clamped": self.clamped,
            "placementTimedOut": self.placement_timed_out,
        });
        if let (Some(r), Value::Object(m)) = (reason, &mut v) {
            m.insert("reason".into(), json!(r));
            if !ok {
                m.insert(
                    "error".into(),
                    json!(format!(
                        "position {r}: requested {},{}, measured {},{}",
                        self.requested.0, self.requested.1, self.position.0, self.position.1
                    )),
                );
            }
        }
        v
    }
}

pub fn set_position<W: PositionWindow>(
    win: &W,
    gate: &PlacementGate,
    label: &str,
    x: i32,
    y: i32,
    cfg: &ViewportCfg,
) -> Result<PositionOutcome, String> {
    let placed = gate.wait(label, cfg.placement_wait);
    if let Some(state) = win.blocked()? {
        return Err(format!(
            "set_position refused: window '{label}' is {state}; restore it first"
        ));
    }
    let want = (f64::from(x), f64::from(y));
    let (target, scale) = place(want, win.width()?, &win.monitors()?)
        .ok_or("set_position refused: no monitor is visible")?;
    win.apply(target.0, target.1, scale)?;
    let start = Instant::now();
    let mut last: Option<(f64, f64)> = None;
    let (position, settled) = loop {
        let read = win.read()?;
        let now = (read.0.round(), read.1.round());
        if last == Some(now) {
            break (now, true);
        }
        if start.elapsed() >= cfg.settle {
            break (now, false);
        }
        last = Some(now);
        std::thread::sleep(cfg.interval);
    };
    // One pixel of slack covers rounding at a fractional scale factor.
    let off = |a: f64, b: f64| (a - b).abs() > 1.0;
    Ok(PositionOutcome {
        requested: (x, y),
        position: (position.0 as i32, position.1 as i32),
        settled,
        clamped: target != want,
        refused: off(position.0, target.0) || off(position.1, target.1),
        placement_timed_out: !placed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::Duration;

    struct Fake {
        state: Option<&'static str>,
        at: Cell<(f64, f64)>,
    }

    impl PositionWindow for Fake {
        fn blocked(&self) -> Result<Option<&'static str>, String> {
            Ok(self.state)
        }
        fn monitors(&self) -> Result<Vec<Area>, String> {
            Ok(vec![Area {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 1040.0,
                scale: 1.0,
            }])
        }
        fn width(&self) -> Result<f64, String> {
            Ok(800.0)
        }
        fn apply(&self, x: f64, y: f64, _scale: f64) -> Result<(), String> {
            self.at.set((x, y));
            Ok(())
        }
        fn read(&self) -> Result<(f64, f64), String> {
            Ok(self.at.get())
        }
    }

    #[test]
    fn a_move_stays_reachable_and_a_maximised_window_is_refused() {
        let cfg = ViewportCfg {
            settle: Duration::from_millis(100),
            interval: Duration::from_millis(1),
            placement_wait: Duration::from_millis(1),
        };
        let gate = PlacementGate::default();
        let win = Fake {
            state: None,
            at: Cell::new((10.0, 10.0)),
        };
        let inside = set_position(&win, &gate, "main", 100, 50, &cfg).unwrap();
        assert_eq!((inside.position, inside.clamped), ((100, 50), false));
        assert_eq!(inside.to_json()["ok"], json!(true));
        let outside = set_position(&win, &gate, "main", 5000, -900, &cfg).unwrap();
        assert_eq!((outside.position, outside.clamped), ((1856, 0), true));

        let maximised = Fake {
            state: Some("maximised"),
            at: Cell::new((0.0, 0.0)),
        };
        let error = set_position(&maximised, &gate, "main", 100, 50, &cfg).unwrap_err();
        assert!(error.contains("maximised"), "{error}");
        assert_eq!(maximised.at.get(), (0.0, 0.0));
    }
}

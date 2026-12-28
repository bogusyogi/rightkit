//! Monitor geometry and the mapping of normalized pointer positions onto it.

/// A rectangle in physical desktop pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// One attached display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    /// The system's device name, the handle for choosing it.
    pub name: String,
    pub rect: Rect,
    pub dpi: u32,
    pub primary: bool,
}

impl Rect {
    /// The pixel under a position given as fractions of this rectangle. Out of range clamps to the edge.
    pub fn pixel(&self, x: f64, y: f64) -> (i32, i32) {
        let axis = |origin: i32, size: u32, at: f64| {
            origin + (at.clamp(0.0, 1.0) * f64::from(size.saturating_sub(1))).round() as i32
        };
        (axis(self.x, self.width, x), axis(self.y, self.height, y))
    }
}

/// The 0..=65535 coordinates that absolute pointer injection over the whole `desktop` needs to land on `pixel`.
/// The system maps them back with `value * size / 65536`, so this rounds up.
pub fn absolute(desktop: Rect, pixel: (i32, i32)) -> (i32, i32) {
    let axis = |origin: i32, size: u32, at: i32| {
        let size = i64::from(size.max(1));
        let offset = (i64::from(at) - i64::from(origin)).clamp(0, size - 1);
        ((offset * 65536 + size - 1) / size).min(65535) as i32
    };
    (
        axis(desktop.x, desktop.width, pixel.0),
        axis(desktop.y, desktop.height, pixel.1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_left_hand_monitor_keeps_every_pixel_after_the_systems_rounding() {
        let desktop = Rect {
            x: -2560,
            y: 0,
            width: 2560 + 3840,
            height: 2160,
        };
        let monitor = Rect {
            x: -2560,
            y: 200,
            width: 2560,
            height: 1440,
        };
        assert_eq!(monitor.pixel(0.0, 0.0), (-2560, 200));
        assert_eq!(monitor.pixel(1.0, 2.0), (-1, 1639));
        for x in monitor.x..0 {
            let (ax, _) = absolute(desktop, (x, 200));
            let back = i64::from(ax) * i64::from(desktop.width) / 65536 + i64::from(desktop.x);
            assert_eq!(back, i64::from(x));
        }
    }
}

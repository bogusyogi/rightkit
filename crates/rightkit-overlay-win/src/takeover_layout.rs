//! Where a takeover overlay's windows go: four shades around a hole that stays lit, and a small
//! card below the hole, above it, or at the bottom of the desktop. Physical pixels, edges
//! exclusive on the right and bottom.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Px {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

impl Px {
    pub fn w(&self) -> i32 {
        self.r - self.l
    }

    pub fn h(&self) -> i32 {
        self.b - self.t
    }

    pub fn solid(&self) -> bool {
        self.w() >= 1 && self.h() >= 1
    }

    pub fn grow(&self, by: i32) -> Px {
        Px {
            l: self.l - by,
            t: self.t - by,
            r: self.r + by,
            b: self.b + by,
        }
    }

    pub fn within(&self, outer: Px) -> Px {
        Px {
            l: self.l.max(outer.l),
            t: self.t.max(outer.t),
            r: self.r.min(outer.r),
            b: self.b.min(outer.b),
        }
    }
}

/// The shades above, below, left and right of `hole` within `all`. Some may be empty.
pub fn shade_bands(all: Px, hole: Px) -> [Px; 4] {
    [
        Px {
            l: all.l,
            t: all.t,
            r: all.r,
            b: hole.t,
        },
        Px {
            l: all.l,
            t: hole.b,
            r: all.r,
            b: all.b,
        },
        Px {
            l: all.l,
            t: hole.t,
            r: hole.l,
            b: hole.b,
        },
        Px {
            l: hole.r,
            t: hole.t,
            r: all.r,
            b: hole.b,
        },
    ]
}

/// A `width` by `height` card for `hole`: right-aligned with it, below when it fits, else above,
/// else at the bottom of `all`, with a 10 pixel gap.
pub fn card_area(all: Px, hole: Px, width: i32, height: i32) -> Px {
    let mut top = hole.b + 10;
    if top + height > all.b {
        top = hole.t - height - 10;
        if top < all.t {
            top = (all.b - height - 10).max(all.t);
        }
    }
    let left = (hole.r - width).clamp(all.l, (all.r - width).max(all.l));
    Px {
        l: left,
        t: top,
        r: left + width,
        b: top + height,
    }
}

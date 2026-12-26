//! Where a one-line strip of equal cards is scrolled to, and how it follows the selected card.
//! Lengths are along the strip, in the host's pixels. The host animates and draws.
//! [`Surface`] says which of the host's two views of the history its switches open.

/// The view that shows the clipboard history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// The strip; its shortcut is registered only then.
    Strip,
    /// The launcher's clipboard list.
    Launcher,
    Off,
}

impl Surface {
    /// From the host's switches: history, strip and launcher.
    pub fn of(history: bool, strip: bool, launcher: bool) -> Self {
        if !history {
            Surface::Off
        } else if strip {
            Surface::Strip
        } else if launcher {
            Surface::Launcher
        } else {
            Surface::Off
        }
    }
}

/// The cards in the strip and the space they scroll in.
#[derive(Clone, Copy, Debug)]
pub struct StripGeometry {
    pub count: usize,
    pub card: f32,
    pub gap: f32,
    pub room: f32,
}

impl StripGeometry {
    /// The length of all the cards and the gaps between them.
    pub fn run(&self) -> f32 {
        let n = self.count as f32;
        n * self.card + (n - 1.0).max(0.0) * self.gap
    }

    /// The farthest the strip scrolls.
    pub fn most(&self) -> f32 {
        (self.run() - self.room).max(0.0)
    }

    /// The distance from one card's start to the next one's.
    pub fn step(&self) -> f32 {
        self.card + self.gap
    }

    /// The index `delta` cards from `selected`, kept inside the strip; 0 when it is empty.
    pub fn moved(&self, selected: usize, delta: isize) -> usize {
        let last = self.count.saturating_sub(1) as isize;
        (selected as isize).saturating_add(delta).clamp(0, last) as usize
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StripScroll {
    pub at: f32,
    /// Where an animated scroll is heading.
    pub goal: Option<f32>,
}

impl StripScroll {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn clamp(&mut self, geometry: StripGeometry) {
        let most = geometry.most();
        self.at = self.at.clamp(0.0, most);
        if let Some(goal) = self.goal.as_mut() {
            *goal = goal.clamp(0.0, most);
        }
    }

    /// Brings card `index` into view. With `animate` the move becomes the goal and `true` is
    /// returned when one was set; without it the strip jumps.
    pub fn reveal(&mut self, index: usize, geometry: StripGeometry, animate: bool) -> bool {
        let start = index as f32 * geometry.step();
        let current = self.goal.unwrap_or(self.at);
        let mut goal = current;
        if start < current {
            goal = start;
        } else if start + geometry.card > current + geometry.room {
            goal = start + geometry.card - geometry.room;
        }
        goal = goal.clamp(0.0, geometry.most());
        if (goal - current).abs() < 0.5 {
            return false;
        }
        if animate {
            self.goal = Some(goal);
        } else {
            self.at = goal;
            self.goal = None;
        }
        animate
    }

    /// One wheel notch of half a card step per unit of `notches`; a positive value scrolls back.
    pub fn wheel(&mut self, notches: f32, geometry: StripGeometry) {
        self.goal = None;
        self.at -= notches * geometry.step() / 2.0;
        self.clamp(geometry);
    }
}

/// The scroll of a row of tabs of these widths, `gap` apart and followed by a control `tail`
/// wide, held within what runs past `room`.
pub fn tab_row_scroll(at: f32, widths: &[f32], tail: f32, gap: f32, room: f32) -> f32 {
    let run = widths.iter().sum::<f32>() + tail + gap * widths.len() as f32;
    at.clamp(0.0, (run - room).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_row_scrolls_only_what_runs_past_its_room() {
        let widths = [50.0, 60.0];
        assert_eq!(tab_row_scroll(500.0, &widths, 20.0, 4.0, 100.0), 38.0);
        assert_eq!(tab_row_scroll(-3.0, &widths, 20.0, 4.0, 100.0), 0.0);
        assert_eq!(tab_row_scroll(10.0, &widths, 20.0, 4.0, 300.0), 0.0);
    }

    fn geometry(count: usize) -> StripGeometry {
        StripGeometry {
            count,
            card: 100.0,
            gap: 10.0,
            room: 250.0,
        }
    }

    #[test]
    fn a_short_strip_does_not_scroll() {
        let mut scroll = StripScroll::default();
        scroll.wheel(-3.0, geometry(2));
        assert_eq!(scroll.at, 0.0);
        assert_eq!(geometry(0).run(), 0.0);
        assert_eq!(geometry(0).moved(0, 1), 0);
    }

    #[test]
    fn reveal_moves_only_far_enough() {
        let mut scroll = StripScroll::default();
        assert!(!scroll.reveal(1, geometry(5), true));
        assert!(scroll.reveal(3, geometry(5), true));
        assert_eq!(scroll.goal, Some(180.0));
        assert!(!scroll.reveal(0, geometry(5), false));
        assert_eq!(scroll.goal, None);
        assert_eq!(scroll.at, 0.0);
    }

    #[test]
    fn selection_stays_in_the_strip() {
        assert_eq!(geometry(3).moved(1, 5), 2);
        assert_eq!(geometry(3).moved(1, -5), 0);
    }
}

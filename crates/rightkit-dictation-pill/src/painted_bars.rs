//! The level bars as a painter holds them: stepped once for each painted frame, never for a
//! layout pass.

use std::sync::{Mutex, PoisonError};

use crate::bars::{BarState, BarTunings};
use crate::look::{Pass, PillScene};

#[derive(Debug, Default)]
pub struct PaintedBars<const N: usize> {
    state: Mutex<BarState<N>>,
}

impl<const N: usize> PaintedBars<N> {
    pub fn new() -> PaintedBars<N> {
        PaintedBars {
            state: Mutex::new(BarState::new()),
        }
    }

    /// The bar levels to draw for `scene`. A [`Pass::Layout`] leaves the motion where it is and
    /// answers all zeroes.
    pub fn levels(&self, tunings: &BarTunings, scene: &PillScene, pass: Pass) -> [f32; N] {
        match pass {
            Pass::Paint => {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.step(
                    tunings,
                    scene.mode,
                    scene.level,
                    scene.now_ms,
                    scene.now_secs,
                    scene.animations,
                );
                state.buf
            }
            Pass::Layout => [0.0; N],
        }
    }
}

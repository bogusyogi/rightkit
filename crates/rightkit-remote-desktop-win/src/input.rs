//! Input events and the rules deciding what may be injected: view only until enabled, no stale geometry, nothing on a
//! protected desktop, and every held key or button remembered until its release was accepted.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    /// A keyboard scan code, with the extended-key bit.
    Key {
        scan: u16,
        extended: bool,
        down: bool,
    },
    Button {
        button: Button,
        down: bool,
    },
    /// Wheel movement, 120 per notch; positive is right and away from the user.
    Scroll {
        dx: i32,
        dy: i32,
    },
    /// A position as fractions (0 to 1) of the captured monitor.
    Move {
        x: f64,
        y: f64,
    },
}

impl Input {
    fn is_release(&self) -> bool {
        matches!(
            self,
            Input::Key { down: false, .. } | Input::Button { down: false, .. }
        )
    }

    fn release(&self) -> Option<Input> {
        match *self {
            Input::Key { scan, extended, .. } => Some(Input::Key {
                scan,
                extended,
                down: false,
            }),
            Input::Button { button, .. } => Some(Input::Button {
                button,
                down: false,
            }),
            Input::Scroll { .. } | Input::Move { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    ViewOnly,
    Protected,
    StaleGeometry,
    BadPosition,
}

/// The control state of one session.
#[derive(Debug, Default)]
pub struct Control {
    pub enabled: bool,
    pub protected: bool,
    pub generation: u32,
    held: Vec<Input>,
}

impl Control {
    /// Whether `input`, aimed at geometry `generation`, may be injected now. Releases of held keys and buttons pass
    /// even when stale or view only, so nothing can stick.
    pub fn admit(&self, generation: u32, input: &Input) -> Result<(), Refusal> {
        if self.protected {
            return Err(Refusal::Protected);
        }
        if input.is_release() && self.held.iter().any(|h| h.release() == Some(*input)) {
            return Ok(());
        }
        if !self.enabled {
            return Err(Refusal::ViewOnly);
        }
        if generation != self.generation {
            return Err(Refusal::StaleGeometry);
        }
        match input {
            Input::Move { x, y } if !(x.is_finite() && y.is_finite()) => Err(Refusal::BadPosition),
            _ => Ok(()),
        }
    }

    /// Records an input the system accepted.
    pub fn injected(&mut self, input: Input) {
        let Some(release) = input.release() else {
            return;
        };
        self.held.retain(|h| h.release() != Some(release));
        if !input.is_release() {
            self.held.push(input);
        }
    }

    /// The releases still owed, newest first. Each stays owed until passed to [`Control::injected`].
    pub fn releases(&self) -> Vec<Input> {
        self.held.iter().rev().filter_map(Input::release).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIFT_DOWN: Input = Input::Key {
        scan: 0x2a,
        extended: false,
        down: true,
    };

    #[test]
    fn a_held_key_is_owed_until_its_release_is_accepted_even_after_control_ends() {
        let mut control = Control {
            enabled: true,
            ..Control::default()
        };
        control.injected(SHIFT_DOWN);
        control.injected(SHIFT_DOWN);
        control.enabled = false;
        control.generation = 1;
        let owed = control.releases();
        assert_eq!(owed.len(), 1);
        assert_eq!(control.admit(0, &owed[0]), Ok(()));
        assert_eq!(control.admit(1, &SHIFT_DOWN), Err(Refusal::ViewOnly));
        control.protected = true;
        assert_eq!(control.admit(1, &owed[0]), Err(Refusal::Protected));
        assert_eq!(control.releases(), owed);
        control.injected(owed[0]);
        assert!(control.releases().is_empty());
    }

    #[test]
    fn input_aimed_at_old_geometry_is_refused() {
        let control = Control {
            enabled: true,
            generation: 2,
            ..Control::default()
        };
        let click = Input::Button {
            button: Button::Left,
            down: true,
        };
        assert_eq!(control.admit(1, &click), Err(Refusal::StaleGeometry));
        assert_eq!(control.admit(2, &click), Ok(()));
    }
}

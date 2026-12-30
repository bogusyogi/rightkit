use super::*;

pub fn inherited_push_control() -> Option<PushRequestControl> {
    INHERITED_PUSH_CONTROL.with(|slot| slot.borrow().clone())
}

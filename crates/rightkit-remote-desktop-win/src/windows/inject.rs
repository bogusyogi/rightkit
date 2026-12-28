//! `SendInput` for one [`Input`].

use ::windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
    MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
};

use super::system::{virtual_desktop, Aware};
use crate::geometry::absolute;
use crate::{Button, Error, Input, Rect};

fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn key(scan: u16, extended: bool, down: bool) -> INPUT {
    let mut flags: KEYBD_EVENT_FLAGS = KEYEVENTF_SCANCODE;
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Injects one input; positions are fractions of `monitor`.
pub fn send(monitor: Rect, input: Input) -> Result<(), Error> {
    let _aware = Aware::enter();
    let events = match input {
        Input::Key {
            scan,
            extended,
            down,
        } => vec![key(scan, extended, down)],
        Input::Button { button, down } => {
            let (press, release, data) = match button {
                Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
                Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
                Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
                Button::Back => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 1),
                Button::Forward => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 2),
            };
            vec![mouse(if down { press } else { release }, 0, 0, data)]
        }
        Input::Scroll { dx, dy } => [(MOUSEEVENTF_WHEEL, dy), (MOUSEEVENTF_HWHEEL, dx)]
            .into_iter()
            .filter(|(_, amount)| *amount != 0)
            .map(|(flags, amount)| mouse(flags, 0, 0, amount))
            .collect(),
        Input::Move { x, y } => {
            let (ax, ay) = absolute(virtual_desktop(), monitor.pixel(x, y));
            let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
            vec![mouse(flags, ax, ay, 0)]
        }
    };
    if events.is_empty() {
        return Ok(());
    }
    let sent = unsafe { SendInput(&events, size_of::<INPUT>() as i32) };
    if sent as usize == events.len() {
        Ok(())
    } else {
        Err(Error::NotInjected)
    }
}

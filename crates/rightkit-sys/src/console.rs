use std::io;
use std::sync::OnceLock;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetConsoleCtrlHandler(
        handler: Option<unsafe extern "system" fn(u32) -> i32>,
        add: i32,
    ) -> i32;
    fn FreeConsole() -> i32;
}

static HANDLER: OnceLock<fn(u32) -> bool> = OnceLock::new();

extern "system" fn on_event(kind: u32) -> i32 {
    match HANDLER.get() {
        Some(handler) => i32::from(handler(kind)),
        None => 0,
    }
}

pub fn install_ctrl_handler(handler: fn(u32) -> bool) -> io::Result<()> {
    if HANDLER.set(handler).is_err() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "a console control handler is already installed",
        ));
    }
    // SAFETY: `on_event` has the HandlerRoutine signature and lives for the whole process.
    if unsafe { SetConsoleCtrlHandler(Some(on_event), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn free_console() -> bool {
    // SAFETY: no arguments; failing (no console) is harmless.
    unsafe { FreeConsole() != 0 }
}

#[cfg(test)]
mod tests {
    use super::install_ctrl_handler;
    use std::io;

    fn decline(_kind: u32) -> bool {
        false
    }

    // The handler is installed once per process, and this is the only test that installs one.
    #[test]
    fn a_second_control_handler_is_refused_as_already_exists() {
        assert!(
            install_ctrl_handler(decline).is_ok(),
            "the first handler installs"
        );
        let second = install_ctrl_handler(decline).expect_err("the second install is refused");
        assert_eq!(second.kind(), io::ErrorKind::AlreadyExists);
    }
}

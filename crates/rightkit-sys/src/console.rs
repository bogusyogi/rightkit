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

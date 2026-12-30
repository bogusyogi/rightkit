#![cfg(windows)]

use super::*;
use std::os::windows::process::CommandExt;

#[link(name = "shell32")]
unsafe extern "system" {
    fn CommandLineToArgvW(line: *const u16, argc: *mut i32) -> *mut *mut u16;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn LocalFree(memory: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
}

/// The argument line this crate builds is read back unchanged by the system's own parser.
#[test]
fn windows_parser_round_trips_regular_arguments() {
    let args = [
        OsString::from(""),
        OsString::from("space tab\tend"),
        OsString::from("embedded\"quote"),
        OsString::from("slash\\\"quote"),
        OsString::from(r"trailing space \\"),
        OsString::from("plain\\"),
        OsString::from("🦀"),
        OsString::from_wide(&[0xd800, 32, 0xdc00]),
    ];
    let mut command = Command::new("C:\\Program Files\\daemon.exe");
    command.args(&args);
    let line = command_line(&command, &[]).unwrap();
    let mut argc = 0;
    let argv = unsafe { CommandLineToArgvW(line.as_ptr(), &mut argc) };
    assert!(!argv.is_null());
    struct Arguments(*mut *mut u16);
    impl Drop for Arguments {
        fn drop(&mut self) {
            unsafe {
                LocalFree(self.0.cast());
            }
        }
    }
    let _guard = Arguments(argv);
    assert_eq!(argc as usize, args.len() + 1);
    for (index, expected) in std::iter::once(command.get_program())
        .chain(args.iter().map(OsString::as_os_str))
        .enumerate()
    {
        let pointer = unsafe { *argv.add(index) };
        let mut length = 0;
        while unsafe { *pointer.add(length) } != 0 {
            length += 1;
        }
        let actual = unsafe { std::slice::from_raw_parts(pointer, length) };
        assert_eq!(actual, expected.encode_wide().collect::<Vec<_>>());
    }
}

#[test]
fn raw_arguments_are_appended_verbatim() {
    // windowless: unit test builds the argument list only; never spawned
    let mut command = Command::new("cmd.exe");
    command.arg("/c").raw_arg("echo first & echo second");
    let line = command_line(&command, &[1]).unwrap();
    assert_eq!(
        String::from_utf16(&line[..line.len() - 1]).unwrap(),
        "\"cmd.exe\" /c echo first & echo second"
    );
}

/// A NUL cannot be passed on a command line: it is refused before anything is spawned.
#[test]
fn embedded_nul_is_rejected_before_spawn() {
    // windowless: unit test builds the argument list only; never spawned
    let mut command = Command::new("cmd.exe");
    command.arg("bad\0argument");
    assert_eq!(
        command_line(&command, &[]).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
}

/// Batch files: `%` is escaped so cmd cannot expand it, and a line break is refused.
#[test]
fn batch_arguments_reject_line_breaks_and_escape_expansions() {
    // windowless: unit test builds the argument list only; never spawned
    let mut command = Command::new("script.cmd");
    command.arg("%PATH%");
    let line = batch_command_line(Path::new("C:\\script.cmd"), &command, &[]).unwrap();
    assert!(String::from_utf16(&line[..line.len() - 1])
        .unwrap()
        .contains("%%cd:~,%PATH%%cd:~,%"));
    command.arg("bad\nargument");
    assert_eq!(
        batch_command_line(Path::new("C:\\script.cmd"), &command, &[])
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
}

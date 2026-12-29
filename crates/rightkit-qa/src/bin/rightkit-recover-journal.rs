//! Recovery only. Never start a worker, launch an app or create a snapshot.
use std::process::ExitCode;

fn main() -> ExitCode {
    if !std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("recover-pending")])
    {
        eprintln!("usage: rightkit-recover-journal recover-pending");
        return ExitCode::from(2);
    }
    let root = rightkit_qa::storage::managed_root(None);
    match rightkit_qa::snapshot::recover_all(&root) {
        Ok(notes) => {
            eprintln!("Recovery completed with {} journal notices.", notes.len());
            ExitCode::SUCCESS
        }
        Err(_) => {
            eprintln!("Recovery incomplete. Preserve pending journals for review.");
            ExitCode::FAILURE
        }
    }
}

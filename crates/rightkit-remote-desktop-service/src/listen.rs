//! The Unix socket the screen process connects to.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::Arc;

use crate::Desktop;

/// Listens at `path`, for this user only, and attaches each screen process that connects.
///
/// # Errors
/// When the socket cannot be made.
pub fn listen(desktop: Arc<Desktop>, path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    std::thread::Builder::new()
        .name("remote-desktop-listen".to_owned())
        .spawn(move || {
            for stream in listener.incoming().map_while(Result::ok) {
                if let Ok(reader) = stream.try_clone() {
                    // A screen process that cannot be read is dropped; it connects again.
                    let _ = desktop.attach(reader, stream);
                }
            }
        })?;
    Ok(())
}

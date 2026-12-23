//! The text check every path named by a caller passes before the disk is asked about it.
//!
//! On Windows, looking at a file on `\\server\share` contacts that server and can send it the
//! user's login, so `is_file()` on a caller's string is already an effect.

use crate::{GenError, GenResult};
use std::path::PathBuf;

/// Why a path was refused, as every caller reads it.
pub const REFUSED: &str = "network and device paths are not accepted";

/// True for a path Windows reads as a network or device path: two leading slashes in any mix
/// (`\\server\share`, `//server/share`, `\/server`, `\\?\UNC\..`, `\\.\..`), or `\??\`. The one exception is a
/// drive path in its long form (`\\?\C:\..`): this crate hands those out itself, because
/// `canonicalize` returns them on Windows.
pub fn is_network_or_device(raw: &str) -> bool {
    let slash = |c: char| c == '/' || c == '\\';
    if raw.chars().take_while(|c| slash(*c)).count() < 2 {
        return raw.starts_with(slash) && raw.get(1..3) == Some("??");
    }
    !matches!(
        raw.strip_prefix(r"\\?\").map(str::as_bytes),
        Some([drive, b':', b'\\', ..]) if drive.is_ascii_alphabetic()
    )
}

/// The caller's path, or a refusal that never touched the disk.
pub fn caller_path(raw: &str) -> GenResult<PathBuf> {
    if is_network_or_device(raw) {
        return Err(GenError::new("invalid_request", REFUSED));
    }
    Ok(PathBuf::from(raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_network_or_device_path_is_refused_in_every_slash_form() {
        for raw in [
            r"\\server\share\a.png",
            "//server/share/a.png",
            r"\/server\share\a.png",
            r"/\server\share\a.png",
            r"\\?\UNC\server\share\a.png",
            r"\\?\unc\server\share\a.png",
            r"\/?\UNC\server\share\a.png",
            "//?/UNC/server/share/a.png",
            r"\\.\C:\a.png",
            r"\\?\GLOBALROOT\Device\Mup\server\share\a.png",
            r"\\?\C:",
            r"\??\UNC\server\share\a.png",
            r"\??\C:\a.png",
        ] {
            assert_eq!(caller_path(raw).unwrap_err().message, REFUSED, "{raw}");
        }
    }

    #[test]
    fn a_path_on_this_computer_is_accepted_unchanged() {
        for raw in [
            r"C:\media\a.png",
            "C:/media/a.png",
            r"\\?\D:\media\a.png",
            "/Users/me/a.png",
            "a.png",
        ] {
            assert_eq!(caller_path(raw).unwrap(), PathBuf::from(raw), "{raw}");
        }
    }

    /// Every command refuses the path by its text: a look at the disk would answer "not found".
    #[test]
    fn commands_refuse_a_network_path_before_the_disk() {
        let ctx = crate::Context::new(std::env::temp_dir().join("rightkit-caller-path-unused"));
        let net = "//server/share/a.wav";
        let voices = crate::voices::handle;
        let answers = [
            crate::import::import_asset_command(
                &ctx,
                &json!({"path": net, "origin": "supplied"}),
                true,
            ),
            crate::library::delete_asset_command(&ctx, &json!({"path": net})),
            voices(
                &ctx,
                "studio.voices.import_voiceright",
                &json!({"source_dir": net}),
            ),
            voices(
                &ctx,
                "studio.voices.clone_local",
                &json!({"consent": true, "name": "A", "audio_path": net}),
            ),
            voices(
                &ctx,
                "studio.voices.clone_elevenlabs",
                &json!({"consent": true, "name": "A", "audio_path": net}),
            ),
            voices(
                &ctx,
                "studio.voices.export",
                &json!({"format": "wav", "path": net}),
            ),
        ];
        for (n, answer) in answers.into_iter().enumerate() {
            assert_eq!(answer.unwrap_err().message, REFUSED, "command {n}");
        }
    }
}

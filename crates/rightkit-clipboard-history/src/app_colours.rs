//! The colour each source app is marked with, kept beside the history so an app's icon is
//! read once.

use crate::{browse, seal};
use std::collections::HashMap;
use std::path::Path;

const FILE: &str = "appcolours.json";
const MAX_BYTES: usize = 1 << 20;

#[derive(Default)]
pub struct AppColours {
    colours: HashMap<String, u32>,
    loaded: bool,
    /// The file is there but unreadable or corrupt: it is left alone, not overwritten.
    keep_file: bool,
}

impl AppColours {
    /// The colour of the app `id` from its program's icon, `fallback` for an icon with no
    /// colour and for an app that cannot be found.
    #[cfg(windows)]
    pub fn source_colour(&mut self, root: Option<&Path>, id: &str, fallback: u32) -> u32 {
        self.colour(root, id, || {
            let path = crate::capture::app_path(id)?;
            Some(
                rightkit_win_ui::fileicon::of(&path)
                    .and_then(|icon| browse::dominant_colour(&icon.pixels))
                    .unwrap_or(fallback),
            )
        })
        .unwrap_or(fallback)
    }

    /// The colour of the app `id`. `root` is the history folder; `read` gives the colour of an
    /// app not seen before, or `None` when the app cannot be found, which keeps nothing.
    pub fn colour(
        &mut self,
        root: Option<&Path>,
        id: &str,
        read: impl FnOnce() -> Option<u32>,
    ) -> Option<u32> {
        if !self.loaded {
            self.loaded = true;
            if let Some(root) = root {
                let path = root.join(FILE);
                match seal::read(&path).as_deref().map(parse) {
                    Some(Some(colours)) => self.colours = colours,
                    // Saving over a file that is there but did not load would lose its contents.
                    _ => self.keep_file = !matches!(path.try_exists(), Ok(false)),
                }
            }
        }
        if let Some(colour) = self.colours.get(id) {
            return Some(*colour);
        }
        let colour = read()?;
        self.colours.insert(id.to_string(), colour);
        if let Some(root) = root.filter(|_| !self.keep_file) {
            let _ = seal::write(&root.join(FILE), write(&self.colours).as_bytes());
        }
        Some(colour)
    }
}

fn parse(bytes: &[u8]) -> Option<HashMap<String, u32>> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let Ok(serde_json::Value::Object(members)) = serde_json::from_slice(bytes) else {
        return None;
    };
    Some(
        members
            .into_iter()
            .filter_map(|(id, value)| Some((id, value.as_str().and_then(browse::rgb_of)?)))
            .collect(),
    )
}

fn write(colours: &HashMap<String, u32>) -> String {
    let mut out = String::from("{");
    for (index, (id, rgb)) in colours.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push('"');
        for c in id.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c if (c as u32) < 0x20 => out.push(' '),
                c => out.push(c),
            }
        }
        out.push_str(&format!("\":\"#{rgb:06X}\""));
    }
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_reads_back() {
        let colours = HashMap::from([
            (r#"C:\a "b".exe"#.to_string(), 0x01_02_03),
            ("plain".to_string(), 0xFF_00_7F),
        ]);
        assert_eq!(parse(write(&colours).as_bytes()), Some(colours));
        assert!(parse(b"[1]").is_none());
    }

    #[test]
    fn a_corrupt_file_is_not_rewritten() {
        let root = std::env::temp_dir().join(format!("app-colours-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join(FILE);
        std::fs::write(&path, b"not json").unwrap();
        let mut colours = AppColours::default();
        assert_eq!(
            colours.colour(Some(&root), "app", || Some(0x01_02_03)),
            Some(0x01_02_03)
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"not json");
        let _ = std::fs::remove_dir_all(&root);
    }
}

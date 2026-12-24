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
            if let Some(bytes) = root.and_then(|root| seal::read(&root.join(FILE))) {
                self.colours = parse(&bytes);
            }
        }
        if let Some(colour) = self.colours.get(id) {
            return Some(*colour);
        }
        let colour = read()?;
        self.colours.insert(id.to_string(), colour);
        if let Some(root) = root {
            let _ = seal::write(&root.join(FILE), write(&self.colours).as_bytes());
        }
        Some(colour)
    }
}

fn parse(bytes: &[u8]) -> HashMap<String, u32> {
    if bytes.len() > MAX_BYTES {
        return HashMap::new();
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let Ok(serde_json::Value::Object(members)) = serde_json::from_slice(bytes) else {
        return HashMap::new();
    };
    members
        .into_iter()
        .filter_map(|(id, value)| Some((id, value.as_str().and_then(browse::rgb_of)?)))
        .collect()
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
        assert_eq!(parse(write(&colours).as_bytes()), colours);
        assert!(parse(b"[1]").is_empty());
    }
}

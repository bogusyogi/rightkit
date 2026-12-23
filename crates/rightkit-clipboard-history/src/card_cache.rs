//! What a browser reads from the history to show a card or its preview, kept while it is open.

use crate::model::{self, Item, Kind};
use crate::{img, seal};
use std::collections::HashMap;
use std::sync::Arc;

/// The most thumbnails held before the cache starts over.
const THUMBS_MAX: usize = 96;

/// A decoded picture: width, height and premultiplied pixels.
pub type Picture = (usize, usize, Arc<Vec<u32>>);

#[derive(Default)]
pub struct CardCache {
    thumbs: HashMap<String, Option<Picture>>,
    paths: HashMap<String, Vec<String>>,
}

fn decode(png: Vec<u8>, side: u32) -> Option<Picture> {
    img::decode_png(&png, Some(side)).map(|bitmap| {
        (
            bitmap.width as usize,
            bitmap.height as usize,
            Arc::new(img::premultiplied(&bitmap)),
        )
    })
}

impl CardCache {
    pub fn thumb(&mut self, id: &str) -> Option<Picture> {
        if let Some(found) = self.thumbs.get(id) {
            return found.clone();
        }
        if self.thumbs.len() > THUMBS_MAX {
            self.thumbs.clear();
        }
        let loaded = model::root()
            .map(|root| root.join("thumbs").join(format!("{id}.png")))
            .and_then(|path| seal::read(&path))
            .and_then(|png| decode(png, img::THUMB_SIDE));
        self.thumbs.insert(id.to_string(), loaded.clone());
        loaded
    }

    /// The files a copied file item names.
    pub fn paths(&mut self, id: &str) -> Vec<String> {
        if let Some(paths) = self.paths.get(id) {
            return paths.clone();
        }
        let paths = model::with(|store| store.payload(id)).map_or_else(Vec::new, |p| p.paths);
        self.paths.insert(id.to_string(), paths.clone());
        paths
    }

    pub fn clear(&mut self) {
        self.thumbs.clear();
        self.paths.clear();
    }
}

/// The whole text of `item` for a preview, and its picture no larger than `side` if it is one.
pub fn preview_content(item: &Item, side: u32) -> (String, Option<Picture>) {
    let payload = model::with(|store| store.payload(&item.id));
    let text = match (&payload, item.kind) {
        (Some(payload), Kind::File) => payload.paths.join("\n"),
        (Some(payload), _) if !payload.text.is_empty() => payload.text.clone(),
        _ => item.preview.clone(),
    };
    let picture = (item.kind == Kind::Image)
        .then(|| payload.as_ref().and_then(|p| p.png.as_ref()))
        .flatten()
        .and_then(|path| seal::read(path))
        .and_then(|png| decode(png, side));
    (text, picture)
}

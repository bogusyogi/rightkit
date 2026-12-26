//! What a clipboard browser has chosen: the popover's filters, how screenshots stack into cards,
//! the popovers' own state and the rows of the board picker. The host draws them and words them.

use crate::model::{Board, Item, Kind};
use crate::search::{self, Query};

/// The entries of a quick-paste ring: history newest first, never a concealed item or a
/// screenshot, pinned ones first, at most `capacity`.
pub fn ring_items<'a>(
    items: &'a [Item],
    boards: &[Board],
    now: f64,
    capacity: usize,
) -> Vec<&'a Item> {
    let query = search::parse_query("", 0);
    let mut ring: Vec<&Item> = search::search(
        items,
        boards,
        &search::View::History,
        &query,
        now,
        usize::MAX,
    )
    .into_iter()
    .map(|index| &items[index])
    .filter(|item| !item.concealed && !item.screenshot)
    .collect();
    ring.sort_by_key(|item| !item.pinned);
    ring.truncate(capacity);
    ring
}

/// The first line of the preview, trimmed and cut to `length` characters; `None` when blank.
pub fn first_line(item: &Item, length: usize) -> Option<String> {
    let first = item.preview.lines().next().unwrap_or("").trim();
    if first.is_empty() {
        return None;
    }
    Some(first.chars().take(length).collect())
}

/// A colour as `#RRGGBB` (more digits are ignored).
pub fn rgb_of(hex: &str) -> Option<u32> {
    let digits = hex.strip_prefix('#')?;
    if digits.len() < 6 || !digits.is_char_boundary(6) {
        return None;
    }
    u32::from_str_radix(&digits[..6], 16).ok()
}

/// The colour and opacity of a `RRGGBB` or `RRGGBBAA` hex text, with or without `#`.
pub fn hex_parts(hex: &str) -> Option<(u32, f32)> {
    let digits = hex.strip_prefix('#').unwrap_or(hex);
    if !digits.is_ascii() || !matches!(digits.len(), 6 | 8) {
        return None;
    }
    let rgb = u32::from_str_radix(&digits[..6], 16).ok()?;
    let alpha = if digits.len() == 8 {
        f32::from(u8::from_str_radix(&digits[6..], 16).ok()?) / 255.0
    } else {
        1.0
    };
    Some((rgb, alpha))
}

/// A size in decimal units, without trailing zeros.
pub fn bytes_text(bytes: u64) -> String {
    let value = bytes as f64;
    let trimmed = |number: f64, places: usize| {
        let text = format!("{number:.places$}");
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            text
        }
    };
    if bytes == 1 {
        "1 byte".to_string()
    } else if bytes < 1000 {
        format!("{bytes} bytes")
    } else if bytes < 1_000_000 {
        format!("{:.0} KB", value / 1000.0)
    } else if bytes < 1_000_000_000 {
        let mb = value / 1_000_000.0;
        format!("{} MB", trimmed(mb, if mb >= 100.0 { 0 } else { 1 }))
    } else {
        format!("{} GB", trimmed(value / 1_000_000_000.0, 2))
    }
}

/// The part of a link after its host.
pub fn link_path(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    match rest.find(['/', '?', '#']) {
        Some(at) => rest[at..].to_string(),
        None => String::new(),
    }
}

/// The colour of the commonest hue among an icon's premultiplied `0xAARRGGBB` pixels.
pub fn dominant_colour(pixels: &[u32]) -> Option<u32> {
    let mut buckets = [(0u32, 0u32, 0u32, 0u32); 24];
    for pixel in pixels {
        let alpha = (pixel >> 24) & 0xFF;
        if alpha < 128 {
            continue;
        }
        let straight = |shift: u32| (((pixel >> shift) & 0xFF) * 255 / alpha).min(255);
        let (r, g, b) = (straight(16), straight(8), straight(0));
        let (max, min) = (
            r.max(g).max(b) as f32 / 255.0,
            r.min(g).min(b) as f32 / 255.0,
        );
        let lightness = (max + min) / 2.0;
        if !(0.1..=0.95).contains(&lightness) {
            continue;
        }
        let delta = max - min;
        let hue = if delta == 0.0 {
            0.0
        } else if (max - r as f32 / 255.0).abs() < f32::EPSILON {
            ((g as f32 - b as f32) / 255.0 / delta).rem_euclid(6.0)
        } else if (max - g as f32 / 255.0).abs() < f32::EPSILON {
            (b as f32 - r as f32) / 255.0 / delta + 2.0
        } else {
            (r as f32 - g as f32) / 255.0 / delta + 4.0
        };
        let bucket = ((hue / 6.0 * 24.0) as usize).min(23);
        let slot = &mut buckets[bucket];
        slot.0 += r;
        slot.1 += g;
        slot.2 += b;
        slot.3 += 1;
    }
    match buckets.iter().max_by_key(|slot| slot.3) {
        Some(&(r, g, b, n)) if n > 0 => Some(((r / n) << 16) | ((g / n) << 8) | (b / n)),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DatePick {
    #[default]
    Any,
    Today,
    Yesterday,
    Last7,
    Last30,
}

impl DatePick {
    pub const ALL: [DatePick; 5] = [
        DatePick::Any,
        DatePick::Today,
        DatePick::Yesterday,
        DatePick::Last7,
        DatePick::Last30,
    ];

    /// The Unix-second bounds (from, before) of the pick in the zone `offset` seconds off UTC.
    pub fn window(self, now: f64, offset: i64) -> (Option<f64>, Option<f64>) {
        let today = ((now as i64 + offset).div_euclid(86_400) * 86_400 - offset) as f64;
        let days = |n: f64| today - n * 86_400.0;
        match self {
            DatePick::Any => (None, None),
            DatePick::Today => (Some(today), None),
            DatePick::Yesterday => (Some(days(1.0)), Some(today)),
            DatePick::Last7 => (Some(days(6.0)), None),
            DatePick::Last30 => (Some(days(29.0)), None),
        }
    }
}

/// The filters picked in the popover.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picked {
    pub kinds: Vec<Kind>,
    pub apps: Vec<String>,
    pub date: DatePick,
}

impl Picked {
    pub fn active(&self) -> bool {
        !self.kinds.is_empty() || !self.apps.is_empty() || self.date != DatePick::Any
    }

    /// The typed query narrowed by these picks.
    pub fn query(&self, text: &str, now: f64, offset: i64) -> Query {
        let mut query = search::parse_query(text, offset);
        for kind in &self.kinds {
            if !query.filters.types.contains(kind) {
                query.filters.types.push(*kind);
            }
        }
        query.filters.app_ids = self.apps.clone();
        let (from, to) = self.date.window(now, offset);
        if let Some(from) = from {
            query.filters.after = Some(query.filters.after.map_or(from, |at| at.max(from)));
        }
        if let Some(to) = to {
            query.filters.before = Some(query.filters.before.map_or(to, |at| at.min(to)));
        }
        query
    }

    /// Picks a kind (`None` for all). With `several` it joins or leaves the picks; otherwise it
    /// replaces them, or clears them when it was the only one.
    pub fn pick_kind(&mut self, kind: Option<Kind>, several: bool) {
        let Some(kind) = kind else {
            self.kinds.clear();
            return;
        };
        if several {
            match self.kinds.iter().position(|k| *k == kind) {
                Some(at) => {
                    self.kinds.remove(at);
                }
                None => self.kinds.push(kind),
            }
        } else if self.kinds == [kind] {
            self.kinds.clear();
        } else {
            self.kinds = vec![kind];
        }
    }

    pub fn toggle_app(&mut self, id: String) {
        match self.apps.iter().position(|a| *a == id) {
            Some(at) => {
                self.apps.remove(at);
            }
            None => self.apps.push(id),
        }
    }
}

/// One card: the item's index and how many screenshots it stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Card {
    pub item: usize,
    pub stack: usize,
}

/// The cards of the `found` items: with `open`, that stack's members one by one; otherwise, when
/// `grouping`, the screenshots of one stack share a card.
pub fn cards(found: Vec<usize>, items: &[Item], open: Option<&str>, grouping: bool) -> Vec<Card> {
    let mut cards: Vec<Card> = Vec::with_capacity(found.len());
    // The card index of each stack, so a long list of screenshots is not scanned per item.
    let mut stacks: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for index in found {
        let item = &items[index];
        if let Some(open) = open {
            if item.stack_id() == Some(open) {
                cards.push(Card {
                    item: index,
                    stack: 1,
                });
            }
            continue;
        }
        let stack = item.stack_id().filter(|_| item.screenshot && grouping);
        let same = stack.and_then(|stack| stacks.get(stack).copied());
        match same {
            Some(at) => cards[at].stack += 1,
            None => {
                if let Some(stack) = stack {
                    stacks.insert(stack, cards.len());
                }
                cards.push(Card {
                    item: index,
                    stack: 1,
                });
            }
        }
    }
    cards
}

/// The source apps of `items` as (id, name), the most used first.
pub fn apps_seen(items: &[Item]) -> Vec<(String, String)> {
    let mut uses: Vec<(String, String, u64)> = Vec::new();
    for item in items {
        let Some(app) = &item.source else {
            continue;
        };
        match uses.iter_mut().find(|(id, ..)| *id == app.id) {
            Some(entry) => entry.2 += 1 + item.uses,
            None => uses.push((app.id.clone(), app.name.clone(), 1 + item.uses)),
        }
    }
    uses.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });
    uses.into_iter().map(|(id, name, _)| (id, name)).collect()
}

/// A row of the board picker; `new` offers to create a board of the typed name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickRow {
    pub id: String,
    pub title: String,
    pub colour: Option<u32>,
    pub ticked: bool,
    pub new: bool,
}

pub fn picker_rows(boards: &[Board], item: Option<&Item>, needle: &str) -> Vec<PickRow> {
    let needle = needle.trim();
    let folded = search::fold(needle);
    let mut rows: Vec<PickRow> = boards
        .iter()
        .filter(|b| folded.is_empty() || search::fold(&b.name).contains(&folded))
        .map(|b| PickRow {
            id: b.id.clone(),
            title: b.name.clone(),
            colour: rgb_of(&b.colour),
            ticked: item.is_some_and(|i| i.boards.contains(&b.id)),
            new: false,
        })
        .collect();
    if !needle.is_empty() && !boards.iter().any(|b| b.name.eq_ignore_ascii_case(needle)) {
        rows.push(PickRow {
            id: "new".to_string(),
            title: needle.to_string(),
            colour: None,
            ticked: false,
            new: true,
        });
    }
    rows
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Popover {
    Filters,
    Colour { board: String, hex: String },
    Picker { query: Vec<char>, selected: usize },
}

impl Popover {
    /// Takes a typed character. `false` when this popover has no field for it.
    pub fn typed(&mut self, c: char) -> bool {
        match self {
            Popover::Colour { hex, .. } => {
                if (c == '#' || c.is_ascii_hexdigit()) && hex.chars().count() < 7 {
                    hex.push(c);
                }
                true
            }
            Popover::Picker { query, selected } => {
                query.push(c);
                *selected = 0;
                true
            }
            Popover::Filters => false,
        }
    }
}

/// `#RRGGBB` for a typed colour of six hex digits.
pub fn typed_colour(hex: &str) -> Option<String> {
    let digits: String = hex.chars().filter(|c| *c != '#').collect();
    (digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| format!("#{}", digits.to_uppercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_and_links_are_read() {
        assert_eq!(rgb_of("#FF0000AA"), Some(0xFF_0000));
        assert_eq!(rgb_of("red"), None);
        assert_eq!(hex_parts("FF0000"), Some((0xFF_0000, 1.0)));
        assert_eq!(bytes_text(1_500_000), "1.5 MB");
        assert_eq!(link_path("https://a.test/b?c"), "/b?c");
        assert_eq!(typed_colour("#a0b1c2").as_deref(), Some("#A0B1C2"));
        assert_eq!(typed_colour("#a0b"), None);
        assert_eq!(dominant_colour(&[0]), None);
        assert_eq!(dominant_colour(&[0xFF_80_20_20]), Some(0x80_2020));
    }

    #[test]
    fn a_kind_pick_replaces_joins_or_clears() {
        let mut picked = Picked::default();
        picked.pick_kind(Some(Kind::Text), false);
        picked.pick_kind(Some(Kind::Link), true);
        assert_eq!(picked.kinds, [Kind::Text, Kind::Link]);
        picked.pick_kind(Some(Kind::Code), false);
        picked.pick_kind(Some(Kind::Code), false);
        assert!(!picked.active());
    }

    #[test]
    fn yesterday_ends_where_today_begins() {
        let now = 3.0 * 86_400.0 + 10.0;
        assert_eq!(
            DatePick::Yesterday.window(now, 0),
            (Some(2.0 * 86_400.0), Some(3.0 * 86_400.0))
        );
    }
}

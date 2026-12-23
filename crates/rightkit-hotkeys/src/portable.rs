//! The platform-neutral spelling a host stores shortcuts in (`ctrl+opt+shift+cmd+key`, with
//! `delete` and `return`), and the `id=shortcut` list of the ones a person changed.

use crate::{parse_chord, Chord, Modifier, Platform};

const MODIFIERS: [(Modifier, &str, &str); 4] = [
    (Modifier::Ctrl, "ctrl", "Ctrl"),
    (Modifier::Alt, "opt", "Alt"),
    (Modifier::Shift, "shift", "Shift"),
    (Modifier::Win, "cmd", "Win"),
];

/// A stored shortcut as a chord. A global shortcut needs a modifier, so a bare key is `None`.
pub fn parse(text: &str) -> Option<Chord> {
    let kit = text
        .split('+')
        .map(|part| match part {
            "delete" => "backspace",
            key => MODIFIERS
                .iter()
                .find(|(_, stored, _)| *stored == key)
                .map_or(key, |(_, _, kit)| *kit),
        })
        .collect::<Vec<_>>()
        .join("+");
    let chord = parse_chord(&kit).ok()?;
    (!chord.modifiers.is_empty()).then_some(chord)
}

/// The stored spelling of `chord` and what `platform` shows for it.
pub fn texts(chord: &Chord, platform: Platform) -> (String, String) {
    let display = chord.format(platform);
    let shown_key = display.rsplit('+').next().unwrap_or_default();
    let key = match chord.key.name() {
        "enter" => "return",
        "backspace" => "delete",
        _ if !shown_key.chars().all(char::is_alphanumeric) => shown_key,
        name => name,
    };
    let mut text = String::new();
    for (modifier, stored, _) in MODIFIERS {
        if chord.has(modifier) {
            text.push_str(stored);
            text.push('+');
        }
    }
    (text + key, display)
}

/// Whether `entry` is the `id=shortcut` of `id`.
pub fn is_for(entry: &str, id: &str) -> bool {
    entry.split_once('=').is_some_and(|(known, _)| known == id)
}

/// The shortcut chosen for `id`, when one was.
pub fn chosen<'a>(list: &'a [String], id: &str) -> Option<&'a str> {
    list.iter().find_map(|entry| {
        let (known, shortcut) = entry.split_once('=')?;
        (known == id).then_some(shortcut)
    })
}

/// Records `shortcut` for `id`, keeping only what differs from `default`. An empty shortcut
/// turns a shortcut off. Returns `false`, changing nothing, for text that is no shortcut.
pub fn choose(list: &mut Vec<String>, id: &str, shortcut: &str, default: &str) -> bool {
    if !shortcut.is_empty() && parse(shortcut).is_none() {
        return false;
    }
    list.retain(|entry| !is_for(entry, id));
    if shortcut != default {
        list.push(format!("{id}={shortcut}"));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_key_is_no_global_shortcut() {
        assert!(parse("a").is_none());
        assert!(parse("ctrl+opt+a").is_some());
    }

    #[test]
    fn the_stored_spelling_survives_a_round_trip() {
        for stored in ["ctrl+opt+left", "ctrl+opt+cmd+return", "ctrl+opt+delete"] {
            let chord = parse(stored).expect("a shortcut");
            assert_eq!(texts(&chord, Platform::Windows).0, stored);
        }
    }

    #[test]
    fn only_a_change_from_the_default_is_kept() {
        let mut list = Vec::new();
        assert!(choose(&mut list, "a", "ctrl+k", "ctrl+j"));
        assert_eq!(chosen(&list, "a"), Some("ctrl+k"));
        assert!(choose(&mut list, "a", "ctrl+j", "ctrl+j"));
        assert!(list.is_empty());
        assert!(!choose(&mut list, "a", "nonsense", "ctrl+j"));
    }
}

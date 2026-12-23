//! The values that move the figures: settings the host publishes and constants in its source.
//! The host owns both tables and names its subsystems.

use std::collections::BTreeMap;

use serde_json::{Value, json};

/// A setting, with its default on each platform.
#[derive(Clone, Copy, Debug)]
pub struct Setting<A> {
    pub key: &'static str,
    pub area: A,
    pub mac: &'static str,
    pub win: &'static str,
    /// The figures it moves.
    pub moves: &'static str,
}

impl<A> Setting<A> {
    pub const fn new(
        key: &'static str,
        area: A,
        mac: &'static str,
        win: &'static str,
        moves: &'static str,
    ) -> Self {
        Self {
            key,
            area,
            mac,
            win,
            moves,
        }
    }
}

/// A fixed value and where it is written.
#[derive(Clone, Copy, Debug)]
pub struct Constant<A> {
    pub name: &'static str,
    pub area: A,
    pub value: &'static str,
    pub at: &'static str,
    pub moves: &'static str,
}

impl<A> Constant<A> {
    pub const fn new(
        name: &'static str,
        area: A,
        value: &'static str,
        at: &'static str,
        moves: &'static str,
    ) -> Self {
        Self {
            name,
            area,
            value,
            at,
            moves,
        }
    }
}

/// The boolean and number values `document` publishes under `settings` for the table's keys.
pub fn published<A>(document: &Value, settings: &[Setting<A>]) -> BTreeMap<String, Value> {
    settings
        .iter()
        .filter_map(|knob| {
            let value = &document["settings"][knob.key];
            (value.is_boolean() || value.is_number()).then(|| (knob.key.to_string(), value.clone()))
        })
        .collect()
}

/// One row per knob, settings first, of subsystem `only` when given.
pub fn rows<A>(
    settings: &[Setting<A>],
    constants: &[Constant<A>],
    published: &BTreeMap<String, Value>,
    only: Option<&str>,
    name: impl Fn(&A) -> &'static str,
) -> Vec<Value> {
    let wanted = |area: &A| only.is_none_or(|wanted| wanted == name(area));
    let settings = settings
        .iter()
        .filter(|knob| wanted(&knob.area))
        .map(|knob| {
            json!({
                "knob": knob.key,
                "subsystem": name(&knob.area),
                "kind": "setting",
                "value": published.get(knob.key),
                "default": if cfg!(windows) { knob.win } else { knob.mac },
                "moves": knob.moves,
            })
        });
    let constants = constants
        .iter()
        .filter(|knob| wanted(&knob.area))
        .map(|knob| {
            json!({
                "knob": knob.name,
                "subsystem": name(&knob.area),
                "kind": "constant",
                "value": knob.value,
                "at": knob.at,
                "moves": knob.moves,
            })
        });
    settings.chain(constants).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_published_scalars_are_taken_and_rows_follow_the_subsystem() {
        let settings = [
            Setting::new("on", "a", "true", "true", "cpu"),
            Setting::new("text", "b", "-", "-", "cpu"),
        ];
        let document = json!({"settings": {"on": false, "text": "x", "other": 1}});
        let values = published(&document, &settings);
        assert_eq!(values.len(), 1);
        let constants = [Constant::new("tick", "b", "1 s", "x:1", "wk")];
        let found = rows(&settings, &constants, &values, Some("b"), |area| *area);
        assert_eq!(found.len(), 2);
        assert_eq!(found[1]["knob"], "tick");
    }
}

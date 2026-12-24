//! The UI Automation trees of the lease banner and of the takeover, mirroring the windows on
//! screen. The host names the root and publishes the tree.

use crate::lease_window::{LeaseParts, LeaseView};
use crate::takeover_layout::Px;
use crate::takeover_request::TakeoverRequest;
use crate::takeover_window::TakeoverParts;
use rightkit_a11y_win::{shown_key, Bounds, Element, Kind, Tree};

/// The banner as `root`, with a `root.border` for each border strip and `root.end` for its
/// button. `None` while the pill is not on screen.
pub fn lease_tree(root: &str, view: &LeaseView, parts: &LeaseParts<'_>) -> Option<Tree> {
    let bounds = shown_key(parts.pill)?;
    let borders: Vec<Bounds> = parts
        .borders
        .iter()
        .copied()
        .filter_map(shown_key)
        .collect();
    let mut tree = Tree::new();
    let top = tree.add(
        None,
        Element::new(root, Kind::Pane, bounds)
            .named(view.line.as_str())
            .attr("state", if view.held { "held" } else { "warning" })
            .attr("borders", borders.len()),
    );
    for border in borders {
        tree.add(
            Some(top),
            Element::new(format!("{root}.border"), Kind::Pane, border),
        );
    }
    if let Some(bounds) = parts.button.and_then(shown_key) {
        tree.add(
            Some(top),
            Element::new(format!("{root}.end"), Kind::Button, bounds).named(view.button.as_str()),
        );
    }
    Some(tree)
}

/// What the takeover's buttons say.
#[derive(Clone, Copy, Debug)]
pub struct TakeoverNames<'a> {
    pub toggle: &'a str,
    pub stop: &'a str,
    pub done: &'a str,
}

/// The takeover as `root`, with its lit part `root.region`, a `root.shade` for each shade and
/// the buttons `root.toggle`, `root.cancel` and `root.done`. `None` while the card is not on
/// screen.
pub fn takeover_tree(
    root: &str,
    request: &TakeoverRequest,
    hole: Px,
    heading: &str,
    parts: &TakeoverParts<'_>,
    names: TakeoverNames<'_>,
) -> Option<Tree> {
    let bounds = shown_key(parts.card)?;
    let shades: Vec<Bounds> = parts.shades.iter().copied().filter_map(shown_key).collect();
    let mut tree = Tree::new();
    let top = tree.add(
        None,
        Element::new(root, Kind::Pane, bounds)
            .named(heading)
            .attr("source", request.source.name())
            .attr("shades", shades.len()),
    );
    tree.add(
        Some(top),
        Element::new(
            format!("{root}.region"),
            Kind::Group,
            [hole.l, hole.t, hole.r, hole.b],
        )
        .named(request.label.as_str()),
    );
    for shade in shades {
        tree.add(
            Some(top),
            Element::new(format!("{root}.shade"), Kind::Pane, shade),
        );
    }
    for (part, button, name) in [
        ("toggle", parts.toggle, names.toggle),
        ("cancel", parts.stop, names.stop),
        ("done", parts.done, names.done),
    ] {
        if let Some(bounds) = button.and_then(shown_key) {
            tree.add(
                Some(top),
                Element::new(format!("{root}.{part}"), Kind::Button, bounds).named(name),
            );
        }
    }
    Some(tree)
}

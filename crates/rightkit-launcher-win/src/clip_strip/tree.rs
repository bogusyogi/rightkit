//! The strip's accessibility tree. A concealed item gives neither its words as a name nor a
//! preview value.

use super::StripState;
use rightkit_a11y_win::{Element, Kind as Role, Tree, shifted};
use rightkit_clipboard_history::control::Tab;
use rightkit_clipboard_history::model::Kind;
use rightkit_clipboard_history::search::View;

/// How many characters of an untitled item name its card.
const NAME_CHARS: usize = 80;

/// The application's id and names for the tree.
#[derive(Clone, Copy, Debug)]
pub struct StripNames {
    /// The first part of every element's id.
    pub id: &'static str,
    /// The strip itself.
    pub strip: &'static str,
    /// The name of a concealed item's card.
    pub concealed: &'static str,
    /// The preview window.
    pub preview: &'static str,
}

fn view_name(view: &View) -> String {
    match view {
        View::History => "history".to_string(),
        View::Pinned => "pinned".to_string(),
        View::Board(id) => format!("board:{id}"),
    }
}

/// A card's name: the item's title, else the start of its text, else what `kind` calls it. `words`
/// is [`Item::spoken`](rightkit_clipboard_history::model::Item::spoken); an item that gives none is
/// named `concealed_name`.
fn card_name(
    words: Option<(Option<&str>, &str)>,
    concealed_name: &str,
    kind: impl FnOnce() -> String,
) -> String {
    let Some((title, preview)) = words else {
        return concealed_name.to_string();
    };
    title
        .map(str::to_string)
        .or_else(|| Some(preview.chars().take(NAME_CHARS).collect()))
        .filter(|name: &String| !name.trim().is_empty())
        .unwrap_or_else(kind)
}

/// The preview window's element. `item` is the selected item's words and kind; an item that
/// gives no words gives it neither.
fn preview_element(
    id: String,
    name: &str,
    frame: [i32; 4],
    item: Option<(Option<&str>, &str)>,
) -> Element {
    let element = Element::new(id, Role::Group, frame).named(name);
    match item {
        Some((Some(words), kind)) => element.valued(words).attr("kind", kind),
        _ => element,
    }
}

/// The tree of the open strip. `preview` is the preview window's frame while it shows, and
/// `kind_name` words a kind of item.
pub fn tree(
    state: &StripState,
    preview: Option<[i32; 4]>,
    names: &StripNames,
    kind_name: impl Fn(Kind) -> String,
) -> Tree {
    let part = |name: &str| format!("{}.{name}", names.id);
    let origin = state.screen_origin();
    let mut tree = Tree::new();
    let size = (state.size.0 as f32, state.size.1 as f32);
    let strip = tree.add(
        None,
        Element::new(
            part("strip"),
            Role::Pane,
            shifted((0.0, 0.0, size.0, size.1), origin),
        )
        .named(names.strip)
        .attr("view", view_name(&state.browse.view))
        .attr("count", state.browse.cards.len())
        .attr("closing", state.closing),
    );
    for (rect, tab, board) in &state.tabs {
        let (id, view) = match (tab, board) {
            (Tab::View(view), Some(id)) => (id.clone(), view.clone()),
            (Tab::View(View::History), _) => ("history".to_string(), View::History),
            (Tab::View(View::Pinned), _) => ("pinned".to_string(), View::Pinned),
            _ => continue,
        };
        let found = state.browse.snap.boards.iter().find(|b| b.id == id);
        let mut element = Element::new(
            part("board"),
            Role::Button,
            shifted((rect.x, rect.y, rect.w, rect.h), origin),
        )
        .named(found.map_or(id.as_str(), |b| b.name.as_str()))
        .attr("id", &id)
        .attr("active", view == state.browse.view)
        .attr("checked", view == state.browse.view);
        if let Some(board) = found {
            element = element.attr("colour", &board.colour);
        }
        tree.add(Some(strip), element);
    }
    for (position, (rect, card)) in state.card_rects.iter().zip(&state.browse.cards).enumerate() {
        let Some(item) = state.browse.snap.items.get(card.item) else {
            continue;
        };
        let name = card_name(item.spoken(), names.concealed, || kind_name(item.kind));
        tree.add(
            Some(strip),
            Element::new(
                part("card"),
                Role::ListItem,
                shifted((rect.x, rect.y, rect.w, rect.h), origin),
            )
            .named(name)
            .attr("kind", item.kind.as_str())
            .attr("index", position)
            .attr("selected", position == state.browse.selected)
            .attr("focused", position == state.browse.selected)
            .attr("pinned", item.pinned)
            .attr("stack", card.stack),
        );
    }
    if let Some(frame) = preview {
        let item = state.browse.selected_item().map(|item| {
            let words = item.spoken().map(|(_, preview)| preview);
            (words, item.kind.as_str())
        });
        tree.add(
            Some(strip),
            preview_element(part("preview"), names.preview, frame, item),
        );
    }
    tree
}

#[cfg(test)]
mod tests {
    use super::{card_name, preview_element};
    use rightkit_clipboard_history::json;
    use rightkit_clipboard_history::model::{Item, parse_item};

    fn item(concealed: bool) -> Item {
        let row = format!(
            r#"{{"id":"0123abcd","kind":"text","title":"pin","preview":"1234","concealed":{concealed}}}"#
        );
        parse_item(&json::parse(row.as_bytes(), 1024).expect("json")).expect("an item")
    }

    #[test]
    fn a_concealed_preview_carries_no_value_or_kind() {
        let preview = |item: Option<&Item>| {
            let item = item.map(|item| (item.spoken().map(|(_, words)| words), "text"));
            preview_element("s.preview".into(), "Preview", [0, 0, 10, 10], item)
        };
        let hidden = preview(Some(&item(true)));
        assert_eq!(hidden.value, None);
        assert!(hidden.attrs.is_empty());
        let shown = preview(Some(&item(false)));
        assert_eq!(shown.value.as_deref(), Some("1234"));
        assert_eq!(shown.attrs, [("kind".to_string(), "text".to_string())]);
        assert_eq!(preview(None).value, None);
    }

    #[test]
    fn a_concealed_card_never_says_its_words() {
        let name = card_name(item(true).spoken(), "Concealed", || "Text".into());
        assert_eq!(name, "Concealed");
    }

    #[test]
    fn a_card_is_named_by_title_then_text_then_kind() {
        let kind = || "Image".to_string();
        let named = |title: Option<&str>, preview: &str| {
            card_name(Some((title, preview)), "Concealed", kind)
        };
        assert_eq!(named(Some("Notes"), "body"), "Notes");
        assert_eq!(named(None, &"a".repeat(100)), "a".repeat(80));
        assert_eq!(named(None, "  "), "Image");
    }
}

//! The content of a marked page: a removed run of text is one number, whatever it was.
//!
//! Between two things the page still shows on a line there is at most one `TJ` number (or one move)
//! for everything that was taken out between them: the sum. Where nothing shown depends on it (the
//! end of a line or of a text object) there is none. Groups that show nothing are left out.

use std::collections::HashMap;

use lopdf::content::Operation;
use lopdf::{Document, Object, ObjectId};

use super::{deref_obj, matrix_of, number_object, numbers};
use crate::inspect::resolve_inherited;

/// The text state that says what a `TJ` number or a move is worth.
#[derive(Clone, Copy)]
struct State {
    size: f64,
    scale: f64,
    leading: f64,
}

/// The font sizes the page's `ExtGState` entries set.
pub(super) fn font_sizes(doc: &Document, page_id: ObjectId) -> HashMap<Vec<u8>, f64> {
    let states = doc
        .get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|page| resolve_inherited(doc, page, b"Resources"))
        .and_then(|o| deref_obj(doc, o)?.as_dict().ok())
        .and_then(|resources| resources.get(b"ExtGState").ok())
        .and_then(|o| deref_obj(doc, o)?.as_dict().ok());
    states
        .into_iter()
        .flat_map(|states| states.iter())
        .filter_map(|(name, state)| {
            let font = deref_obj(doc, state)?.as_dict().ok()?.get(b"Font").ok()?;
            let size = numbers(deref_obj(doc, font)?.as_array().ok()?);
            Some((name.clone(), *size.last()?))
        })
        .collect()
}

fn shown(item: &Object) -> bool {
    matches!(item, Object::String(text, _) if !text.is_empty())
}

/// False for a show that holds anything but shown strings with at most one number before each.
pub(super) fn is_merged(op: &Operation) -> bool {
    match (op.operator.as_str(), op.operands.first()) {
        ("Tj", Some(item)) => shown(item),
        ("TJ", Some(Object::Array(items))) => {
            items.last().is_some_and(shown)
                && items
                    .windows(2)
                    .all(|pair| shown(&pair[0]) || shown(&pair[1]))
        }
        _ => true,
    }
}

fn rounded(value: f64, unit: f64) -> f64 {
    (value * unit).round() / unit
}

/// What has been moved over since the last thing shown.
struct Pending {
    state: State,
    /// Line moves, each with the leading in force when it was made.
    moves: Vec<(Operation, f64)>,
    /// Pen movement since the last line move, in text space.
    advance: f64,
}

impl Pending {
    fn drop_moves(&mut self, out: &mut Vec<Operation>) {
        // `TD` also sets the leading, which outlasts the move.
        if self.moves.iter().any(|(op, _)| op.operator == "TD") {
            let leading = number_object(self.state.leading);
            out.push(Operation::new("TL", vec![leading]));
        }
        self.moves.clear();
        self.advance = 0.0;
    }

    /// Writes the line moves as one: the last `Tm`, then the sum of the relative ones after it.
    fn flush_moves(&mut self, out: &mut Vec<Operation>) {
        if let [(op, leading)] = self.moves.as_slice() {
            let same = *leading == self.state.leading;
            if same || matches!(op.operator.as_str(), "Td" | "Tm") {
                out.push(op.clone());
                self.moves.clear();
                return;
            }
        }
        if self.moves.is_empty() {
            return;
        }
        let matrix = self.moves.iter().rposition(|(op, _)| op.operator == "Tm");
        let (mut x, mut y) = (0.0, 0.0);
        let after = matrix.map_or(0, |index| index + 1);
        for (op, leading) in &self.moves[after..] {
            if op.operator == "T*" {
                y -= leading;
            } else if let [dx, dy] = numbers(&op.operands)[..] {
                x += dx;
                y += dy;
            }
        }
        if self.moves.iter().any(|(op, _)| op.operator == "TD") {
            let leading = number_object(self.state.leading);
            out.push(Operation::new("TL", vec![leading]));
        }
        if let Some(index) = matrix {
            out.push(self.moves[index].0.clone());
        }
        if after < self.moves.len() {
            let to = [x, y].map(|v| number_object(rounded(v, 1e4)));
            out.push(Operation::new("Td", to.into()));
        }
        self.moves.clear();
    }

    fn line_move(&mut self, op: Operation) {
        self.advance = 0.0;
        if let ("TD", [_, y]) = (op.operator.as_str(), &numbers(&op.operands)[..]) {
            self.state.leading = -y;
        }
        self.moves.push((op, self.state.leading));
    }

    /// Writes the show of `items`, or only remembers how far it moved when it shows nothing.
    fn show(&mut self, items: &[Object], out: &mut Vec<Operation>) {
        let step = self.state.size * self.state.scale / 1000.0;
        let mut array: Vec<Object> = Vec::new();
        for item in items {
            if let Some(number) = crate::inspect::object_number(item) {
                self.advance -= number * step;
            } else if shown(item) {
                if step != 0.0 {
                    let number = rounded(-self.advance / step, 1e3);
                    if number != 0.0 {
                        array.push(number_object(number));
                    }
                }
                self.advance = 0.0;
                array.push(item.clone());
            }
        }
        if array.is_empty() {
            return;
        }
        self.flush_moves(out);
        let op = match array.as_slice() {
            [text @ Object::String(..)] => Operation::new("Tj", vec![text.clone()]),
            _ => Operation::new("TJ", vec![Object::Array(array)]),
        };
        out.push(op);
    }
}

/// `ops`, the whole content of a page, with every removed run written once.
pub(super) fn merge(ops: Vec<Operation>, sizes: &HashMap<Vec<u8>, f64>) -> Vec<Operation> {
    let mut pending = Pending {
        state: State {
            size: 0.0,
            scale: 1.0,
            leading: 0.0,
        },
        moves: Vec::new(),
        advance: 0.0,
    };
    let mut saved: Vec<State> = Vec::new();
    let mut out: Vec<Operation> = Vec::with_capacity(ops.len());
    for op in ops {
        let value = numbers(&op.operands).last().copied();
        match op.operator.as_str() {
            "T*" | "Td" | "TD" | "Tm" => {
                pending.line_move(op);
                continue;
            }
            "Tj" => {
                pending.show(&op.operands, &mut out);
                continue;
            }
            "TJ" => {
                if let Some(Object::Array(items)) = op.operands.first() {
                    pending.show(items, &mut out);
                }
                continue;
            }
            // `'` and `"` are a move and a show.
            "'" | "\"" => {
                if let [word, letter, _] = &op.operands[..] {
                    out.push(Operation::new("Tw", vec![word.clone()]));
                    out.push(Operation::new("Tc", vec![letter.clone()]));
                }
                pending.line_move(Operation::new("T*", vec![]));
                if let Some(text) = op.operands.last() {
                    pending.show(std::slice::from_ref(text), &mut out);
                }
                continue;
            }
            "BT" => {
                pending.moves.clear();
                pending.advance = 0.0;
            }
            "ET" => pending.drop_moves(&mut out),
            "Tf" => pending.state.size = value.unwrap_or(pending.state.size),
            "Tz" => pending.state.scale = value.map_or(pending.state.scale, |v| v / 100.0),
            "TL" => pending.state.leading = value.unwrap_or(pending.state.leading),
            "gs" => {
                let name = op.operands.first().and_then(|o| o.as_name().ok());
                if let Some(size) = name.and_then(|name| sizes.get(name)) {
                    pending.state.size = *size;
                }
            }
            "q" => saved.push(pending.state),
            "Q" => pending.state = saved.pop().unwrap_or(pending.state),
            _ => {}
        }
        out.push(op);
    }
    once_per_setting(one_transform(without_empty_groups(out)))
}

/// Operators that put nothing on the page.
fn is_silent(operator: &str) -> bool {
    const SILENT: [&str; 48] = [
        "q", "Q", "BT", "ET", "BMC", "BDC", "EMC", "MP", "DP", "cm", "w", "J", "j", "M", "d", "ri",
        "i", "gs", "CS", "cs", "SC", "SCN", "sc", "scn", "G", "g", "RG", "rg", "K", "k", "Tc",
        "Tw", "Tz", "TL", "Tf", "Tr", "Ts", "m", "l", "c", "v", "y", "h", "re", "n", "W", "W*",
        "Td",
    ];
    SILENT.contains(&operator)
}

/// Leaves out each `q`..`Q` that shows nothing, the `BT`/`ET` of a text object that shows nothing
/// and marked content with nothing in it.
fn without_empty_groups(ops: Vec<Operation>) -> Vec<Operation> {
    let mut out: Vec<Operation> = Vec::with_capacity(ops.len());
    // Open groups: the operator that closes each, where it starts, whether it shows anything.
    let mut open: Vec<(&str, usize, bool)> = Vec::new();
    for op in ops {
        let closer = match op.operator.as_str() {
            "q" => Some("Q"),
            "BT" => Some("ET"),
            "BMC" | "BDC" => Some("EMC"),
            _ => None,
        };
        if let Some(closer) = closer {
            open.push((closer, out.len(), false));
        } else if open.last().is_some_and(|group| group.0 == op.operator) {
            if let Some((closer, start, shows)) = open.pop() {
                if let Some(outer) = open.last_mut() {
                    outer.2 |= shows;
                }
                match closer {
                    "Q" if !shows => {
                        out.truncate(start);
                        continue;
                    }
                    "ET" if !shows => {
                        out.remove(start);
                        continue;
                    }
                    "EMC" if out.len() == start + 1 => {
                        out.pop();
                        continue;
                    }
                    _ => {}
                }
            }
        } else if !is_silent(&op.operator) || matches!(op.operator.as_str(), "Q" | "ET" | "EMC") {
            // A closer out of turn keeps everything that is open.
            open.iter_mut().for_each(|group| group.2 = true);
        }
        out.push(op);
    }
    out
}

fn is_setting(op: &Operation) -> bool {
    matches!(
        op.operator.as_str(),
        "Tf" | "Tc" | "Tw" | "Tz" | "TL" | "Tr" | "Ts"
    )
}

/// Makes one `cm` of those with nothing but text settings between them: a move of the page space
/// for each removed piece is one move for the run.
fn one_transform(ops: Vec<Operation>) -> Vec<Operation> {
    let mut out: Vec<Operation> = Vec::with_capacity(ops.len());
    // Where the `cm` that the next one can join is.
    let mut last: Option<usize> = None;
    for op in ops {
        if op.operator == "cm" {
            let next = matrix_of(&numbers(&op.operands));
            let first = last.and_then(|index| matrix_of(&numbers(&out[index].operands)));
            if let (Some(index), Some(first), Some(next)) = (last, first, next) {
                let m = next.then(first);
                out[index].operands = [m.a, m.b, m.c, m.d, m.e, m.f]
                    .map(|v| number_object(rounded(v, 1e6)))
                    .into();
                continue;
            }
            last = Some(out.len());
        } else if !is_setting(&op) {
            last = None;
        }
        out.push(op);
    }
    out
}

/// Drops a text setting that only repeats the one in force.
fn once_per_setting(ops: Vec<Operation>) -> Vec<Operation> {
    let mut out: Vec<Operation> = Vec::with_capacity(ops.len());
    for op in ops {
        let repeats = is_setting(&op)
            && out
                .iter()
                .rev()
                .take_while(|before| is_setting(before))
                .find(|before| before.operator == op.operator)
                .is_some_and(|before| before.operands == op.operands);
        if !repeats {
            out.push(op);
        }
    }
    out
}

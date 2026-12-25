//! The content of an edited page, written again from what it still shows.
//!
//! Between two things the page still shows, a removed run leaves **one position move** and nothing
//! else: one `TJ` number, or one `Tm` where the run crossed a line move. State operators are held
//! until something shown needs them, so every change made between two shown things collapses to its
//! final value, a setting that only removed content used is not written, and a `q`, `BT` or marked
//! content group that shows nothing is left out. A clip is held the same way: it is written only
//! when something shown is drawn inside it, and a clip whose shape was made under a mark refuses
//! the page instead of being written.

use std::collections::HashMap;

use lopdf::content::Operation;
use lopdf::{Document, Object, ObjectId};

use super::{bounds_of, deref_obj, hits_inclusive, matrix_of, number_object, numbers};
use crate::inspect::{object_number, resolve_inherited};
use crate::model::{Matrix, PdfRect};

/// How far a rectangle may reach past a mark and still count as made under it.
const UNDER: f64 = 0.5;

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

fn matrix_operands(m: Matrix, unit: f64) -> Vec<Object> {
    [m.a, m.b, m.c, m.d, m.e, m.f]
        .map(|v| number_object(rounded(v, unit)))
        .into()
}

/// The input state that says what a number, a move or a path is worth. Saved by `q`.
#[derive(Clone, Copy)]
struct State {
    size: f64,
    scale: f64,
    leading: f64,
    render: f64,
    ctm: Matrix,
}

/// Something not written yet.
enum Deferred {
    State(Operation),
    Clip(Vec<Operation>),
    /// A clip made under a mark: nothing shown may follow it.
    ClipUnderMark,
}

struct Frame {
    queue: Vec<Deferred>,
    /// What the output has in force, by setting.
    current: HashMap<String, (String, Vec<Object>)>,
    state: State,
}

/// An open `q`, `BT` or marked content group, written when something in it shows.
struct Group {
    closer: &'static str,
    opener: Operation,
    written: bool,
    /// A text object that clipped to glyphs and lost one of them.
    clip_cut: bool,
}

/// The setting an operator sets.
fn setting(op: &Operation) -> String {
    match op.operator.as_str() {
        "g" | "rg" | "k" | "cs" => "fill".to_string(),
        "sc" | "scn" => "fill colour".to_string(),
        "G" | "RG" | "K" | "CS" => "stroke".to_string(),
        "SC" | "SCN" => "stroke colour".to_string(),
        "gs" => {
            let name = op.operands.first().and_then(|o| o.as_name().ok());
            format!("gs {}", String::from_utf8_lossy(name.unwrap_or_default()))
        }
        other => other.to_string(),
    }
}

/// The colour set within a space that a new space resets.
fn within(setting: &str) -> Option<&'static str> {
    match setting {
        "fill" => Some("fill colour"),
        "stroke" => Some("stroke colour"),
        _ => None,
    }
}

/// True for a path that is one rectangle with sides along the page.
fn is_rectangle(points: &[(f64, f64)]) -> bool {
    let along = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 0.01 || (a.1 - b.1).abs() < 0.01;
    matches!(points.len(), 4 | 5)
        && (0..points.len()).all(|i| along(points[i], points[(i + 1) % points.len()]))
}

/// A clip path is under a mark when it is a rectangle lying wholly inside one, or any other shape
/// that reaches into one.
fn under_mark(points: &[(f64, f64)], rects: &[PdfRect]) -> bool {
    let Some(b) = bounds_of(points) else {
        return false;
    };
    if !is_rectangle(points) {
        return hits_inclusive(rects, &b);
    }
    rects.iter().any(|r| {
        b.x >= r.x - UNDER
            && b.y >= r.y - UNDER
            && b.x + b.width <= r.x + r.width + UNDER
            && b.y + b.height <= r.y + r.height + UNDER
    })
}

struct Rewriter<'a> {
    rects: &'a [PdfRect],
    out: Vec<Operation>,
    /// The page's state and one frame for each open `q`.
    frames: Vec<Frame>,
    groups: Vec<Group>,
    /// The input's text line matrix.
    line: Matrix,
    /// Line moves not written yet, each with the leading in force when it was made.
    moves: Vec<(Operation, f64)>,
    /// Pen movement since the last line move, in text space.
    advance: f64,
    /// Something was removed since the last thing shown.
    cut: bool,
    /// The output's line matrix is not the input's.
    detached: bool,
    path: Vec<Operation>,
    points: Vec<(f64, f64)>,
    clip: Option<Operation>,
}

impl Rewriter<'_> {
    fn top(&mut self) -> &mut Frame {
        let last = self.frames.len() - 1;
        &mut self.frames[last]
    }

    fn state(&self) -> State {
        self.frames[self.frames.len() - 1].state
    }

    fn defer(&mut self, op: Operation) {
        let queue = &mut self.top().queue;
        if op.operator == "cm" {
            // Join the last transform when nothing since depends on it.
            for entry in queue.iter_mut().rev() {
                match entry {
                    Deferred::State(before) if before.operator == "cm" => {
                        let next = matrix_of(&numbers(&op.operands));
                        let first = matrix_of(&numbers(&before.operands));
                        if let (Some(next), Some(first)) = (next, first) {
                            before.operands = matrix_operands(next.then(first), 1e6);
                            return;
                        }
                        break;
                    }
                    Deferred::State(before) if before.operator != "gs" => continue,
                    _ => break,
                }
            }
            queue.push(Deferred::State(op));
            return;
        }
        let new = setting(&op);
        let start = queue
            .iter()
            .rposition(|entry| !matches!(entry, Deferred::State(_)))
            .map_or(0, |index| index + 1);
        let tail = queue.split_off(start);
        queue.extend(tail.into_iter().filter(|entry| match entry {
            Deferred::State(before) if before.operator != "cm" => {
                let old = setting(before);
                old != new && Some(old.as_str()) != within(&new)
            }
            _ => true,
        }));
        queue.push(Deferred::State(op));
    }

    /// Writes what frame `index` holds. `None` when it holds a clip made under a mark.
    fn flush(&mut self, index: usize) -> Option<()> {
        let held = self.frames[index].queue.len();
        self.flush_first(index, held)
    }

    /// Writes what frame `index` holds that may not stand inside a text object, and what was held
    /// before it.
    fn flush_outside_text(&mut self, index: usize) -> Option<()> {
        let count = self.frames[index]
            .queue
            .iter()
            .rposition(|entry| !matches!(entry, Deferred::State(op) if op.operator != "cm"))
            .map_or(0, |last| last + 1);
        self.flush_first(index, count)
    }

    fn flush_first(&mut self, index: usize, count: usize) -> Option<()> {
        let frame = &mut self.frames[index];
        let held: Vec<Deferred> = frame.queue.drain(..count).collect();
        for entry in held {
            match entry {
                Deferred::ClipUnderMark => return None,
                Deferred::Clip(ops) => self.out.extend(ops),
                Deferred::State(op) => {
                    if op.operator == "gs" {
                        frame.current.clear();
                    } else if op.operator != "cm" {
                        let name = setting(&op);
                        let value = (op.operator.clone(), op.operands.clone());
                        if frame.current.get(&name) == Some(&value) {
                            continue;
                        }
                        if let Some(colour) = within(&name) {
                            frame.current.remove(colour);
                        }
                        frame.current.insert(name, value);
                    }
                    self.out.push(op);
                }
            }
        }
        Some(())
    }

    /// Writes every open group and all held state: something is about to be shown.
    fn open(&mut self) -> Option<()> {
        let mut depth = 0;
        for index in 0..self.groups.len() {
            let (closer, written) = (self.groups[index].closer, self.groups[index].written);
            if !written {
                match closer {
                    "Q" => self.flush(depth)?,
                    "ET" => self.flush_outside_text(depth)?,
                    _ => {}
                }
                let opener = self.groups[index].opener.clone();
                self.out.push(opener);
                self.groups[index].written = true;
                if closer == "Q" {
                    self.frames[depth + 1].current = self.frames[depth].current.clone();
                }
            }
            if closer == "Q" {
                depth += 1;
            }
        }
        self.flush(depth)
    }

    fn group(&mut self, closer: &'static str, opener: Operation) {
        self.groups.push(Group {
            closer,
            opener,
            written: false,
            clip_cut: false,
        });
    }

    fn close(&mut self, closer: &'static str) {
        let Some(index) = self.groups.iter().rposition(|g| g.closer == closer) else {
            return;
        };
        let group = self.groups.remove(index);
        if closer == "Q" {
            self.frames.pop();
        }
        if group.written {
            self.out.push(Operation::new(closer, vec![]));
        }
        if group.clip_cut {
            self.top().queue.push(Deferred::ClipUnderMark);
        }
    }

    fn line_move(&mut self, mut op: Operation) {
        self.advance = 0.0;
        let n = numbers(&op.operands);
        match (op.operator.as_str(), &n[..]) {
            ("Tm", _) => {
                if let Some(m) = matrix_of(&n) {
                    self.line = m;
                }
            }
            ("Td", &[x, y]) => self.line = Matrix::translation(x, y).then(self.line),
            // `TD` also sets the leading, which outlasts the move.
            ("TD", &[x, y]) => {
                self.line = Matrix::translation(x, y).then(self.line);
                self.top().state.leading = -y;
                self.defer(Operation::new("TL", vec![number_object(-y)]));
                op.operator = "Td".to_string();
            }
            ("T*", _) => {
                let down = -self.state().leading;
                self.line = Matrix::translation(0.0, down).then(self.line);
            }
            _ => {}
        }
        let leading = self.state().leading;
        self.moves.push((op, leading));
    }

    /// Writes the line moves as one: the last `Tm`, then the sum of the relative ones after it.
    fn flush_moves(&mut self) {
        let now = self.state().leading;
        if let [(op, leading)] = self.moves.as_slice() {
            if op.operator != "T*" || *leading == now {
                self.out.push(op.clone());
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
        if let Some(index) = matrix {
            self.out.push(self.moves[index].0.clone());
        }
        if after < self.moves.len() {
            let to = [x, y].map(|v| number_object(rounded(v, 1e4)));
            self.out.push(Operation::new("Td", to.into()));
        }
        self.moves.clear();
    }

    /// Writes the show of `items`, or only remembers how far it moved when it shows nothing. A
    /// boolean in `items` marks the place of a removed glyph.
    fn show(&mut self, items: &[Object]) -> Option<()> {
        let state = self.state();
        let step = state.size * state.scale / 1000.0;
        let mut array: Vec<Object> = Vec::new();
        let mut moved = None;
        for item in items {
            if matches!(item, Object::Boolean(_)) {
                self.cut = true;
                if state.render >= 4.0 {
                    if let Some(text) = self.groups.iter_mut().rev().find(|g| g.closer == "ET") {
                        text.clip_cut = true;
                    }
                }
            } else if let Some(number) = object_number(item) {
                self.advance -= number * step;
            } else if shown(item) {
                // Line moves come before the whole show. Once one of its strings is taken, a run
                // cut further along is a number inside it: moving the line then would move the
                // strings already taken.
                if array.is_empty() && !self.moves.is_empty() && (self.cut || self.detached) {
                    let to = if self.cut {
                        Matrix::translation(self.advance, 0.0).then(self.line)
                    } else {
                        self.line
                    };
                    self.detached = self.cut && self.advance != 0.0;
                    if self.cut {
                        self.advance = 0.0;
                    }
                    self.moves.clear();
                    moved = Some(Operation::new("Tm", matrix_operands(to, 1e4)));
                }
                if step != 0.0 {
                    let number = rounded(-self.advance / step, 1e3);
                    if number != 0.0 {
                        array.push(number_object(number));
                    }
                }
                self.advance = 0.0;
                self.cut = false;
                array.push(item.clone());
            }
        }
        if array.is_empty() {
            return Some(());
        }
        self.open()?;
        match moved {
            Some(op) => self.out.push(op),
            None => self.flush_moves(),
        }
        let op = match array.as_slice() {
            [text @ Object::String(..)] => Operation::new("Tj", vec![text.clone()]),
            _ => Operation::new("TJ", vec![Object::Array(array)]),
        };
        self.out.push(op);
        Some(())
    }

    fn run(&mut self, op: Operation, sizes: &HashMap<Vec<u8>, f64>) -> Option<()> {
        let value = numbers(&op.operands).last().copied();
        match op.operator.as_str() {
            "q" => {
                let state = self.state();
                self.frames.push(Frame {
                    queue: Vec::new(),
                    current: HashMap::new(),
                    state,
                });
                self.group("Q", op);
            }
            "Q" => self.close("Q"),
            "BT" => {
                self.line = Matrix::IDENTITY;
                self.moves.clear();
                self.advance = 0.0;
                self.detached = false;
                self.group("ET", op);
            }
            "ET" => {
                self.moves.clear();
                self.close("ET");
            }
            "BMC" | "BDC" => self.group("EMC", op),
            "EMC" => self.close("EMC"),
            // Marked points put nothing on the page.
            "MP" | "DP" => {}
            "cm" => {
                if let Some(m) = matrix_of(&numbers(&op.operands)) {
                    let state = &mut self.top().state;
                    state.ctm = m.then(state.ctm);
                }
                self.defer(op);
            }
            "Tf" => {
                if let Some(size) = value {
                    self.top().state.size = size;
                }
                self.defer(op);
            }
            "Tz" => {
                if let Some(scale) = value {
                    self.top().state.scale = scale / 100.0;
                }
                self.defer(op);
            }
            "TL" => {
                if let Some(leading) = value {
                    self.top().state.leading = leading;
                }
                self.defer(op);
            }
            "Tr" => {
                if let Some(render) = value {
                    self.top().state.render = render;
                }
                self.defer(op);
            }
            "gs" => {
                let name = op.operands.first().and_then(|o| o.as_name().ok());
                if let Some(size) = name.and_then(|name| sizes.get(name)) {
                    self.top().state.size = *size;
                }
                self.defer(op);
            }
            "Tc" | "Tw" | "Ts" | "w" | "J" | "j" | "M" | "d" | "ri" | "i" | "CS" | "cs" | "SC"
            | "SCN" | "sc" | "scn" | "G" | "g" | "RG" | "rg" | "K" | "k" => self.defer(op),
            "T*" | "Td" | "TD" | "Tm" => self.line_move(op),
            "Tj" => self.show(&op.operands)?,
            "TJ" => {
                if let Some(Object::Array(items)) = op.operands.first() {
                    self.show(items)?;
                }
            }
            // `'` and `"` are a move and a show.
            "'" | "\"" => {
                if let [word, letter, _] = &op.operands[..] {
                    self.defer(Operation::new("Tw", vec![word.clone()]));
                    self.defer(Operation::new("Tc", vec![letter.clone()]));
                }
                self.line_move(Operation::new("T*", vec![]));
                if let Some(text) = op.operands.last() {
                    self.show(std::slice::from_ref(text))?;
                }
            }
            "m" | "l" | "c" | "v" | "y" | "re" => {
                let n = numbers(&op.operands);
                let ctm = self.state().ctm;
                if op.operator == "re" {
                    if let [x, y, w, h] = n[..] {
                        for corner in [(x, y), (x + w, y), (x + w, y + h), (x, y + h)] {
                            self.points.push(ctm.transform(corner));
                        }
                    }
                } else {
                    for pair in n.as_chunks::<2>().0 {
                        self.points.push(ctm.transform((pair[0], pair[1])));
                    }
                }
                self.path.push(op);
            }
            "h" => self.path.push(op),
            "W" | "W*" => self.clip = Some(op),
            "n" => {
                if let Some(clip) = self.clip.take() {
                    let entry = if under_mark(&self.points, self.rects) {
                        Deferred::ClipUnderMark
                    } else {
                        let mut ops = std::mem::take(&mut self.path);
                        ops.push(clip);
                        ops.push(op);
                        Deferred::Clip(ops)
                    };
                    self.top().queue.push(entry);
                }
                self.path.clear();
                self.points.clear();
            }
            "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                self.open()?;
                self.out.append(&mut self.path);
                let clip = self.clip.take();
                self.out.extend(clip);
                self.out.push(op);
                self.points.clear();
            }
            _ => {
                self.open()?;
                self.out.push(op);
            }
        }
        Some(())
    }
}

/// `ops`, the whole content of a page, written again, with the number of `q` it leaves open.
/// `None` when something shown would be drawn inside a clip made under one of `rects`.
pub(super) fn rewrite(
    ops: Vec<Operation>,
    sizes: &HashMap<Vec<u8>, f64>,
    rects: &[PdfRect],
) -> Option<(Vec<Operation>, usize)> {
    // The settings a page starts with, so that returning to one writes nothing.
    let current = [("Tc", 0), ("Tw", 0), ("Tz", 100), ("Ts", 0), ("Tr", 0)]
        .into_iter()
        .map(|(name, value)| {
            let value = (name.to_string(), vec![Object::Integer(value)]);
            (name.to_string(), value)
        })
        .collect();
    let mut rewriter = Rewriter {
        rects,
        out: Vec::with_capacity(ops.len()),
        frames: vec![Frame {
            queue: Vec::new(),
            current,
            state: State {
                size: 0.0,
                scale: 1.0,
                leading: 0.0,
                render: 0.0,
                ctm: Matrix::IDENTITY,
            },
        }],
        groups: Vec::new(),
        line: Matrix::IDENTITY,
        moves: Vec::new(),
        advance: 0.0,
        cut: false,
        detached: false,
        path: Vec::new(),
        points: Vec::new(),
        clip: None,
    };
    for op in ops {
        rewriter.run(op, sizes)?;
    }
    let mut out = rewriter.out;
    let mut open = 0;
    for group in rewriter.groups.iter().rev().filter(|group| group.written) {
        if group.closer == "Q" {
            open += 1;
        } else {
            out.push(Operation::new(group.closer, vec![]));
        }
    }
    Some((out, open))
}

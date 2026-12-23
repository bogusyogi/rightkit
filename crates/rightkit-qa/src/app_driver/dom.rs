//! Reads, presses, waits, pointer, window-frame and control-layout helpers on a running owner-door
//! app. Every selector, label and wait comes from the caller.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::{must, Step};
use crate::desktop_capture::{Obs, Rect};
use crate::harness::Scenario;
use crate::live_app::{has_text, norm, wait_until};
use crate::owner::{ClickOpts, DomMatch, Locator, WaitSpec, WaitState, WaitTarget};
use crate::owner_launch::RunningApp;

/// How a journey reads the page text: [`body_text`], [`raw_body_text`] or its own.
pub type ReadText = fn(&RunningApp) -> Step<String>;

pub fn all(app: &RunningApp, css: &str) -> Step<Vec<DomMatch>> {
    let reply = must(
        &format!("read {css}"),
        app.dom(&Locator::css(css), true, None),
    )?;
    Ok(reply.matches)
}

/// [`all`], with the door's `no_match` answer read as no element.
pub fn all_or_none(app: &RunningApp, css: &str) -> Step<Vec<DomMatch>> {
    match app.dom(&Locator::css(css), true, None) {
        Ok(reply) => Ok(reply.matches),
        Err(error) if error.to_string().contains("no_match") => Ok(Vec::new()),
        Err(error) => Err(format!("read {css}: {error}")),
    }
}

pub fn first(app: &RunningApp, css: &str) -> Step<Option<DomMatch>> {
    let reply = must(
        &format!("read {css}"),
        app.dom(&Locator::css(css), false, None),
    )?;
    Ok(reply.matches.into_iter().next())
}

pub fn count(app: &RunningApp, locator: &Locator) -> Step<u64> {
    let reply = must(
        &format!("read {}", locator.describe()),
        app.dom(locator, false, None),
    )?;
    Ok(reply.count)
}

/// The whitespace-normalized text of the first element at `css`.
pub fn text_of(app: &RunningApp, css: &str) -> Step<Option<String>> {
    Ok(first(app, css)?.map(|found| norm(&found.text)))
}

/// The whitespace-normalized page text; empty when there is no body.
pub fn body_text(app: &RunningApp) -> Step<String> {
    Ok(text_of(app, "body")?.unwrap_or_default())
}

/// The page text as the door reports it.
pub fn raw_body_text(app: &RunningApp) -> Step<String> {
    app.dom_one(&Locator::css("body"), None)
        .map(|body| body.text)
        .map_err(|error| error.to_string())
}

/// `text` with every whitespace character removed.
pub fn squash(text: &str) -> String {
    text.split_whitespace().collect::<String>()
}

pub fn tap(app: &RunningApp, locator: &Locator) -> Step<()> {
    must(
        &format!("click {}", locator.describe()),
        app.click(locator, &ClickOpts::default(), None),
    )?;
    Ok(())
}

pub fn press(app: &RunningApp, css: &str) -> Step<()> {
    tap(app, &Locator::css(css))
}

pub fn tap_at(app: &RunningApp, point: (f64, f64)) -> Step<()> {
    must(
        "click at a point",
        app.click_at(point.0, point.1, &ClickOpts::default(), None),
    )?;
    Ok(())
}

pub fn wait_present(app: &RunningApp, css: &str, within: Duration) -> Step<()> {
    must(
        &format!("wait for {css}"),
        app.wait_for(&WaitSpec::present(Locator::css(css)).timeout(within), None),
    )?;
    Ok(())
}

pub fn wait_absent(app: &RunningApp, css: &str, within: Duration) -> Step<()> {
    must(
        &format!("wait for {css} to go"),
        app.wait_for(&WaitSpec::absent(Locator::css(css)).timeout(within), None),
    )?;
    Ok(())
}

/// The index of the first of `locators` that is present.
pub fn wait_any(app: &RunningApp, locators: Vec<Locator>, within: Duration) -> Step<i64> {
    let reply = must(
        "wait for one of several elements",
        app.wait_for(
            &WaitSpec::any_of(locators, WaitState::Present).timeout(within),
            None,
        ),
    )?;
    Ok(reply.which)
}

pub fn body_has(app: &RunningApp, read: ReadText, needle: &str) -> bool {
    read(app).is_ok_and(|body| has_text(&body, needle))
}

/// Panics when the page text does not show `needle` in time.
pub fn wait_body_has(app: &RunningApp, read: ReadText, needle: &str, within: Duration) {
    wait_until(&format!("the page shows {needle:?}"), within, || {
        let text = read(app)?;
        Ok(has_text(&text, needle).then_some(()))
    });
}

/// Panics when the page text still shows `needle` at the deadline.
pub fn wait_body_lacks(app: &RunningApp, read: ReadText, needle: &str, within: Duration) {
    wait_until(
        &format!("the page text no longer shows {needle:?}"),
        within,
        || {
            let text = read(app)?;
            Ok((!has_text(&text, needle)).then_some(()))
        },
    );
}

/// Whether the normalized page text shows any of `needles` within the time.
pub fn text_within(app: &RunningApp, needles: &[&str], within: Duration) -> bool {
    let deadline = Instant::now() + within;
    loop {
        if let Ok(text) = body_text(app) {
            if needles.iter().any(|needle| has_text(&text, needle)) {
                return true;
            }
        }
        if Instant::now() > deadline {
            return false;
        }
        crate::util::sleep_ms(250);
    }
}

fn checked_within(app: &RunningApp, css: &str, within: Duration) -> bool {
    let spec =
        WaitSpec::new(WaitTarget::One(Locator::css(css)), WaitState::Checked).timeout(within);
    app.wait(&spec, None).is_ok_and(|reply| reply.matched)
}

/// Ticks the control at `input`: clicks it, then each of `fallbacks`, until it reads checked. For a
/// control whose input is drawn by its label or row.
pub fn tick(
    app: &RunningApp,
    input: &str,
    fallbacks: &[Locator],
    settle: Duration,
    within: Duration,
) -> Step<()> {
    wait_present(app, input, within)?;
    let mut tries = vec![Locator::css(input)];
    tries.extend(fallbacks.iter().cloned());
    for target in &tries {
        if app.click(target, &ClickOpts::default(), None).is_ok()
            && checked_within(app, input, settle)
        {
            return Ok(());
        }
    }
    Err(format!("tick the control: {input:?}"))
}

/// Saves `<name>.png` in the scenario directory and keeps it as evidence.
pub fn shot(sc: &Scenario, app: &RunningApp, name: &str) -> Step<()> {
    let path = sc.dir().join(format!("{name}.png"));
    must(
        "save scenario screenshot",
        app.screenshot_to(&path, None, None),
    )?;
    sc.keep(name, &path);
    Ok(())
}

/// Writes `value` as pretty JSON to `name` in the scenario directory.
pub fn write_json(sc: &Scenario, name: &str, value: &Value) -> Step<()> {
    let path = sc.dir().join(name);
    let body = must(
        "encode the journey log",
        serde_json::to_string_pretty(value),
    )?;
    must("write the journey log", std::fs::write(&path, body))
}

pub fn viewport(app: &RunningApp, width: u32, height: u32) -> Step<(u32, u32)> {
    must("set the viewport", app.set_viewport(width, height, None))
}

/// Waits for `ready` with hidden animations finished.
pub fn settle(app: &RunningApp, ready: &str, within: Duration) -> Step<()> {
    must(
        "wait for the page to settle",
        app.wait_for(
            &WaitSpec::present(Locator::css(ready))
                .timeout(within)
                .finishing_hidden_animations(),
            None,
        ),
    )?;
    Ok(())
}

/// Turns the wheel by `dy` with the pointer in the content area (right of a sidebar).
pub fn scroll_content(app: &RunningApp, width: u32, height: u32, dy: f64) -> Step<()> {
    must(
        "scroll the page",
        app.wheel(
            f64::from(width) * 0.62,
            f64::from(height) * 0.55,
            0.0,
            dy,
            None,
        ),
    )?;
    Ok(())
}

/// Parks the pointer in the bottom right corner.
pub fn park(app: &RunningApp, width: u32, height: u32) -> Step<()> {
    must(
        "park the pointer",
        app.move_to(f64::from(width) - 2.0, f64::from(height) - 2.0, None),
    )?;
    Ok(())
}

/// Moves the pointer to the first match that has a box; `false` when none has one.
pub fn hover_first(app: &RunningApp, locator: &Locator) -> Step<bool> {
    let reply = must(
        &format!("find {}", locator.describe()),
        app.dom(locator, true, None),
    )?;
    let Some(point) = reply.matches.iter().find_map(DomMatch::center) else {
        return Ok(false);
    };
    must("move the pointer", app.move_to(point.0, point.1, None))?;
    Ok(true)
}

/// A command run from a command palette, and the attribute that shows it took effect.
#[derive(Debug, Clone, Copy)]
pub struct PaletteCommand<'a> {
    /// Key chord that opens the palette.
    pub chord: &'a str,
    /// The palette's text input.
    pub input: &'a str,
    /// What is typed.
    pub query: &'a str,
    /// The command once it is the selected row.
    pub selected: &'a str,
    /// The palette itself, which closes after the command.
    pub palette: &'a str,
    pub target: &'a str,
    pub attribute: &'a str,
    pub value: &'a str,
}

/// Runs `command`; `before_choosing` runs while the palette shows the selected row.
pub fn run_palette_command(
    app: &RunningApp,
    command: &PaletteCommand<'_>,
    within: Duration,
    before_choosing: impl FnOnce() -> Step<()>,
) -> Step<()> {
    must("open the command palette", app.key(command.chord, None))?;
    filter_palette(app, command.input, command.query, command.selected, within)?;
    before_choosing()?;
    must("choose the command", app.key("enter", None))?;
    must(
        "wait for the command to take effect",
        app.wait_for(
            &WaitSpec::attribute(
                Locator::css(command.target),
                command.attribute,
                command.value,
            )
            .timeout(within),
            None,
        ),
    )?;
    wait_absent(app, command.palette, within)
}

fn filter_palette(
    app: &RunningApp,
    input: &str,
    query: &str,
    selected: &str,
    within: Duration,
) -> Step<()> {
    wait_present(app, input, within)?;
    must("type the command", app.type_text(query, None))?;
    wait_present(app, selected, within)
}

/// In a palette that is opening: types `query`, chooses the row `selected` and waits for
/// `palette` to close.
pub fn activate_palette_command(
    app: &RunningApp,
    input: &str,
    query: &str,
    selected: &str,
    palette: &str,
    within: Duration,
) -> Step<()> {
    filter_palette(app, input, query, selected, within)?;
    must("choose the command", app.key("enter", None))?;
    wait_absent(app, palette, within)
}

/// Whether any accessibility node of the window `label` mentions `needle`, ignoring case.
pub fn window_mentions(app: &RunningApp, label: &str, needle: &str) -> bool {
    let needle = needle.to_lowercase();
    match app.ax(Some(label), None) {
        Ok(reply) => reply
            .nodes
            .iter()
            .any(|node| node.to_string().to_lowercase().contains(&needle)),
        Err(_) => false,
    }
}

/// Whether the one element at `locator` reads as checked, pressed or selected.
pub fn is_chosen(app: &RunningApp, locator: &Locator) -> bool {
    app.dom_one(locator, None)
        .map(|found| {
            ["aria-checked", "aria-pressed", "aria-selected"]
                .iter()
                .any(|name| found.attr(name) == Some("true"))
        })
        .unwrap_or(false)
}

/// The centre of the `index`th visible match; `None` when there is none or it has no box.
pub fn visible_center(
    app: &RunningApp,
    locator: &Locator,
    index: usize,
) -> Step<Option<(f64, f64)>> {
    let reply = must(
        &format!("read {}", locator.describe()),
        app.dom(locator, true, None),
    )?;
    Ok(reply
        .matches
        .iter()
        .filter(|found| found.visible)
        .nth(index)
        .and_then(DomMatch::center))
}

/// The first match that is visible, enabled and has a box.
pub fn first_usable(app: &RunningApp, css: &str) -> Step<Option<DomMatch>> {
    Ok(all(app, css)?.into_iter().find(|found| {
        found.visible && found.state.disabled != Some(true) && found.center().is_some()
    }))
}

/// The attribute `name` of the one element at `css`; empty when it has none.
pub fn attribute(app: &RunningApp, css: &str, name: &str) -> Step<String> {
    let found = must(
        &format!("read {css}"),
        app.dom_one(&Locator::css(css), None),
    )?;
    Ok(found.attr(name).unwrap_or("").to_string())
}

/// Waits for the attribute `name` of `css` to read `value`.
pub fn wait_attribute(
    app: &RunningApp,
    css: &str,
    name: &str,
    value: &str,
    within: Duration,
) -> Step<()> {
    must(
        &format!("wait for {css} to read {name}={value}"),
        app.wait_for(
            &WaitSpec::attribute(Locator::css(css), name, value).timeout(within),
            None,
        ),
    )?;
    Ok(())
}

/// Panics unless the trimmed text of the one element at `css` becomes `want`.
pub fn wait_trimmed_text(app: &RunningApp, css: &str, want: &str, what: &str, within: Duration) {
    wait_until(what, within, || {
        let found = app
            .dom_one(&Locator::css(css), None)
            .map_err(|error| error.to_string())?;
        Ok((found.text.trim() == want).then_some(()))
    });
}

/// The visible matches of `css` that leave a `width` wide window sideways, one line each.
pub fn outside_width(app: &RunningApp, css: &str, width: u32) -> Step<Vec<String>> {
    Ok(all(app, css)?
        .iter()
        .filter(|found| found.visible)
        .filter_map(|found| {
            let bounds = rect(found)?;
            (!bounds.within_width(width)).then(|| {
                format!(
                    "{} at x={} w={}",
                    found.attr("aria-label").unwrap_or(found.text.trim()),
                    bounds.x,
                    bounds.w
                )
            })
        })
        .collect())
}

/// The frame of the window `label` as report JSON: null while hidden, `{error}` when unreadable.
pub fn window_json(app: &RunningApp, label: &str) -> Value {
    match window_frame(app, label) {
        Ok(Some(found)) => found.to_json(),
        Ok(None) => Value::Null,
        Err(error) => json!({ "error": error }),
    }
}

/// One reading of a window and its companion.
pub struct PairSample {
    /// Time since the watch started.
    pub since: Duration,
    pub primary: Option<Rect>,
    pub companion: Option<Rect>,
}

/// Samples both windows every `gap` until `after_first` has passed since the companion first
/// showed, or `give_up` without it. A `primary` read error fails; a companion one reads as hidden.
pub fn watch_companion_window(
    app: &RunningApp,
    primary: &str,
    companion: &str,
    after_first: Duration,
    give_up: Duration,
    gap: Duration,
) -> Step<Vec<PairSample>> {
    let start = Instant::now();
    let mut first_seen: Option<Instant> = None;
    let mut samples = Vec::new();
    loop {
        let primary_frame = window_frame(app, primary)?;
        let companion_frame = window_frame(app, companion).ok().flatten();
        let taken = PairSample {
            since: start.elapsed(),
            primary: primary_frame,
            companion: companion_frame,
        };
        if first_seen.is_none() && taken.companion.is_some() {
            first_seen = Some(Instant::now());
        }
        samples.push(taken);
        match first_seen {
            Some(seen) if seen.elapsed() >= after_first => break,
            None if start.elapsed() >= give_up => break,
            _ => {}
        }
        std::thread::sleep(gap);
    }
    Ok(samples)
}

/// Writes `body` to `report.json` in a scratch folder `name` and keeps it as evidence.
pub fn keep_report(sc: &Scenario, name: &str, body: &Value) -> Step<()> {
    let dir = sc.scratch(name);
    let path = dir.join("report.json");
    must("create the report folder", std::fs::create_dir_all(&dir))?;
    let text = must("serialise the report", serde_json::to_string_pretty(body))?;
    must("write the report", std::fs::write(&path, text))?;
    sc.keep(name, &path);
    Ok(())
}

/// Panics unless every `<name>.png` in the scenario directory has bytes; returns their index rows.
pub fn assert_captures(sc: &Scenario, names: &[String]) -> Vec<Value> {
    let captures: Vec<Value> = names
        .iter()
        .map(|name| {
            let bytes = std::fs::metadata(sc.dir().join(format!("{name}.png")))
                .map(|meta| meta.len())
                .unwrap_or(0);
            json!({ "case": name, "file": format!("{name}.png"), "bytes": bytes })
        })
        .collect();
    for entry in &captures {
        assert!(
            entry["bytes"].as_u64().unwrap_or(0) > 0,
            "capture {entry} is empty"
        );
    }
    captures
}

/// The box of a DOM match.
pub fn rect(found: &DomMatch) -> Option<Rect> {
    Rect::from_bounds(&found.bounds)
}

/// A control with its accessible label, tooltip text and box.
#[derive(Clone, Debug)]
pub struct Control {
    pub aria: String,
    pub tip: String,
    pub rect: Option<Rect>,
}

/// The visible controls at `css`; `tip_attribute` holds each one's tooltip text.
pub fn controls(app: &RunningApp, css: &str, tip_attribute: &str) -> Step<Vec<Control>> {
    Ok(all(app, css)?
        .into_iter()
        .filter(|found| found.visible)
        .map(|found| Control {
            aria: found.attr("aria-label").unwrap_or("").to_string(),
            tip: found.attr(tip_attribute).unwrap_or("").to_string(),
            rect: rect(&found),
        })
        .collect())
}

/// Panics when `area` has no control, a control leaves the window or two overlap.
pub fn assert_controls_clean(
    controls: &[Control],
    width: u32,
    height: u32,
    context: &str,
    area: &str,
) -> Step<()> {
    assert!(!controls.is_empty(), "{context}: the {area} shows no rows");
    for control in controls {
        let Some(found) = control.rect else {
            return Err(format!(
                "{context}: {area} row {:?} has no box",
                control.tip
            ));
        };
        assert!(
            found.inside(width, height),
            "{context}: {area} row {:?} sits outside the window: {found:?}",
            control.tip
        );
    }
    for (index, first) in controls.iter().enumerate() {
        for second in controls.iter().skip(index + 1) {
            if let (Some(a), Some(b)) = (first.rect, second.rect) {
                assert!(
                    !a.overlaps(&b),
                    "{context}: {area} rows {:?} and {:?} overlap",
                    first.tip,
                    second.tip
                );
            }
        }
    }
    Ok(())
}

/// The visible tooltip reads `tip`, stays inside the window and covers none of `controls`. Returns
/// its text and box.
pub fn assert_tooltip_clear(
    app: &RunningApp,
    controls: &[Control],
    tip: &str,
    size: (u32, u32),
    context: &str,
    area: &str,
    within: Duration,
) -> Step<Value> {
    let tooltip = Locator::role("tooltip", None);
    must(
        "wait for the tooltip",
        app.wait_for(&WaitSpec::visible(tooltip.clone()).timeout(within), None),
    )?;
    let shown = must("read the tooltip", app.dom_one(&tooltip, None))?;
    assert!(
        has_text(&shown.text, tip),
        "{context}: the tooltip reads {:?}, wanted {tip:?}",
        shown.text
    );
    let Some(found) = rect(&shown) else {
        return Err(format!("{context}: the {tip} tooltip has no box"));
    };
    assert!(
        found.inside(size.0, size.1),
        "{context}: the {tip} tooltip leaves the window: {found:?}"
    );
    let covered: Vec<&str> = controls
        .iter()
        .filter(|control| control.rect.is_some_and(|other| other.overlaps(&found)))
        .map(|control| control.tip.as_str())
        .collect();
    assert!(
        covered.is_empty(),
        "{context}: the {tip} tooltip covers {area} controls {covered:?}"
    );
    Ok(json!({ "text": shown.text, "x": found.x, "y": found.y, "w": found.w, "h": found.h }))
}

/// The frame of the native window `label`; `None` while it is not visible.
pub fn window_frame(app: &RunningApp, label: &str) -> Step<Option<Rect>> {
    let reply = app
        .ax(Some(label), None)
        .map_err(|error| format!("ax {label}: {error}"))?;
    if reply.visible != Some(true) {
        return Ok(None);
    }
    Rect::from_bounds(&reply.frame).map(Some).ok_or_else(|| {
        format!(
            "ax {label} returned a frame that is not a rectangle: {}",
            reply.frame
        )
    })
}

/// The backing scale the app reports for `label`; 1 when it reports none.
pub fn frame_scale(app: &RunningApp, label: &str) -> f64 {
    app.ax(Some(label), None)
        .ok()
        .and_then(|reply| reply.frame.get("scale").and_then(Value::as_f64))
        .unwrap_or(1.0)
}

pub fn wait_window_visible(app: &RunningApp, label: &str, timeout: Duration) -> Rect {
    wait_until(&format!("the {label} window is visible"), timeout, || {
        window_frame(app, label)
    })
}

pub fn wait_window_hidden(app: &RunningApp, label: &str, timeout: Duration) {
    wait_until(&format!("the {label} window is hidden"), timeout, || {
        Ok(window_frame(app, label)?.is_none().then_some(()))
    })
}

fn observed(app: &RunningApp, label: &str, rect: Rect) -> Obs {
    Obs {
        label: label.to_string(),
        id: 0,
        rect,
        scale: frame_scale(app, label),
    }
}

/// The app's visible windows among `primary` (a read error fails) and `companions` (a companion
/// that cannot be read is left out).
pub fn observe_windows(app: &RunningApp, primary: &str, companions: &[&str]) -> Step<Vec<Obs>> {
    let mut found = Vec::new();
    if let Some(rect) = window_frame(app, primary)? {
        found.push(observed(app, primary, rect));
    }
    for label in companions {
        if let Ok(Some(rect)) = window_frame(app, label) {
            found.push(observed(app, label, rect));
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn control(tip: &str, x: f64) -> Control {
        Control {
            aria: String::new(),
            tip: tip.to_string(),
            rect: Some(Rect {
                x,
                y: 0.0,
                w: 10.0,
                h: 10.0,
            }),
        }
    }

    #[test]
    fn squash_removes_all_whitespace() {
        assert_eq!(squash(" a \n b\tc "), "abc");
    }

    #[test]
    fn separate_controls_inside_the_window_are_clean() {
        let rows = [control("a", 0.0), control("b", 10.0)];
        assert_eq!(
            assert_controls_clean(&rows, 100, 100, "dark", "bar"),
            Ok(())
        );
    }

    #[test]
    #[should_panic(expected = "overlap")]
    fn overlapping_controls_fail() {
        let rows = [control("a", 0.0), control("b", 5.0)];
        let outcome = assert_controls_clean(&rows, 100, 100, "dark", "bar");
        assert!(outcome.is_ok());
    }

    #[test]
    #[should_panic(expected = "shows no rows")]
    fn an_empty_area_fails() {
        let outcome = assert_controls_clean(&[], 100, 100, "dark", "bar");
        assert!(outcome.is_ok());
    }
}

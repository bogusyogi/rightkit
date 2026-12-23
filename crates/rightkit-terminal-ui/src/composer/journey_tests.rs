//! Composer behaviour as a user drives it: slash popup, multi-line input, editing
//! keys, history, Vim mode and the external-editor hand-off.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;
use crate::terminal::{Background, ColorDepth};

/// A composer that treats every key as typed by hand: a test feeds keys faster
/// than a person could, which the paste-burst detector would read as a paste.
fn composer() -> Composer {
    let mut composer = Composer::new();
    composer.draft.disable_paste_burst = true;
    composer
}

fn key(composer: &mut Composer, code: KeyCode, modifiers: KeyModifiers) {
    composer.handle(&Event::Key(KeyEvent::new(code, modifiers)));
}

fn press(composer: &mut Composer, code: KeyCode) {
    key(composer, code, KeyModifiers::NONE);
}

fn ctrl(composer: &mut Composer, ch: char) {
    key(composer, KeyCode::Char(ch), KeyModifiers::CONTROL);
}

fn type_text(composer: &mut Composer, text: &str) {
    for ch in text.chars() {
        press(composer, KeyCode::Char(ch));
    }
}

fn submit(composer: &mut Composer, text: &str) -> Vec<Intent> {
    type_text(composer, text);
    press(composer, KeyCode::Enter);
    composer.drain_intents()
}

fn draft(composer: &Composer) -> String {
    composer.current_text()
}

fn screen(composer: &mut Composer) -> String {
    let theme = Theme::new(Background::Dark, ColorDepth::Monochrome);
    let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            composer.render(frame, area, &theme);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    (0..20)
        .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn slash_popup_filters_and_esc_closes_it_but_keeps_the_text() {
    let mut composer = composer();
    type_text(&mut composer, "/");
    let all = screen(&mut composer);
    for command in ["/new", "/undo"] {
        assert!(all.contains(command), "popup lists {command}:\n{all}");
    }

    type_text(&mut composer, "he");
    let narrowed = screen(&mut composer);
    assert!(
        narrowed.contains("/help") && !narrowed.contains("/undo"),
        "{narrowed}"
    );
    assert!(narrowed.contains("Show available commands"), "{narrowed}");

    press(&mut composer, KeyCode::Esc);
    assert!(!composer.popup_active());
    assert_eq!(
        draft(&composer),
        "/he",
        "Esc closes the popup, never the text"
    );
    assert!(composer.drain_intents().is_empty());
}

#[test]
fn the_popup_labels_a_typed_alias_with_its_canonical_action() {
    let mut composer = composer();
    type_text(&mut composer, "/e");
    let exit = screen(&mut composer);
    assert!(exit.contains("/exit  (quit)"), "{exit}");
    press(&mut composer, KeyCode::Esc);

    composer.set_text("");
    type_text(&mut composer, "/cl");
    let clear = screen(&mut composer);
    assert!(clear.contains("/clear  (new)"), "{clear}");
}

#[test]
fn a_slash_prefix_and_enter_typed_in_one_burst_run_the_command() {
    // Paste-burst detection stays on: this is the "/pla\r" in one terminal write case.
    let mut composer = Composer::new();
    composer.set_completion_catalog(vec![CompletionCandidate::new("plan", "Show the plan")]);
    for ch in "/pla".chars() {
        press(&mut composer, KeyCode::Char(ch));
    }
    press(&mut composer, KeyCode::Enter);
    assert_eq!(
        composer.drain_intents(),
        vec![Intent::Submit("/plan".into())]
    );
    assert!(composer.is_empty());
}

#[test]
fn alt_enter_and_bracketed_paste_keep_newlines_and_do_not_submit() {
    let mut composer = composer();
    type_text(&mut composer, "first line");
    key(&mut composer, KeyCode::Enter, KeyModifiers::ALT);
    type_text(&mut composer, "second line");
    assert_eq!(draft(&composer), "first line\nsecond line");
    assert!(
        composer.drain_intents().is_empty(),
        "Alt+Enter must not submit"
    );

    key(&mut composer, KeyCode::Enter, KeyModifiers::ALT);
    composer.handle(&Event::Paste("pasted a\npasted b\npasted c".into()));
    let expected = "first line\nsecond line\npasted a\npasted b\npasted c";
    assert_eq!(draft(&composer), expected);
    assert!(
        composer.drain_intents().is_empty(),
        "paste newlines are content, not submits"
    );

    press(&mut composer, KeyCode::Enter);
    assert_eq!(
        composer.drain_intents(),
        vec![Intent::Submit(expected.into())]
    );
}

#[test]
fn readline_keys_move_kill_and_yank() {
    let mut composer = composer();
    type_text(&mut composer, "alpha beta gamma");
    ctrl(&mut composer, 'w');
    assert_eq!(draft(&composer).trim_end(), "alpha beta");
    ctrl(&mut composer, 'y');
    assert_eq!(draft(&composer), "alpha beta gamma");

    ctrl(&mut composer, 'a');
    type_text(&mut composer, ">> ");
    ctrl(&mut composer, 'e');
    type_text(&mut composer, " <<");
    assert_eq!(draft(&composer), ">> alpha beta gamma <<");

    press(&mut composer, KeyCode::Left);
    press(&mut composer, KeyCode::Left);
    press(&mut composer, KeyCode::Backspace);
    ctrl(&mut composer, 'k');
    assert_eq!(draft(&composer), ">> alpha beta gamma");

    ctrl(&mut composer, 'u');
    assert_eq!(draft(&composer), "");
    ctrl(&mut composer, 'y');
    assert_eq!(draft(&composer), ">> alpha beta gamma");
}

#[test]
fn up_and_down_recall_history_and_ctrl_r_searches_it() {
    let mut composer = composer();
    submit(&mut composer, "question alpha");
    submit(&mut composer, "question bravo");

    press(&mut composer, KeyCode::Up);
    assert_eq!(draft(&composer), "question bravo");
    press(&mut composer, KeyCode::Up);
    assert_eq!(draft(&composer), "question alpha");
    press(&mut composer, KeyCode::Down);
    assert_eq!(draft(&composer), "question bravo");
    press(&mut composer, KeyCode::Down);
    assert_eq!(draft(&composer), "");

    ctrl(&mut composer, 'r');
    type_text(&mut composer, "alph");
    assert!(composer.history_search.is_some());
    assert_eq!(draft(&composer), "question alpha", "the match is previewed");
    press(&mut composer, KeyCode::Enter);
    assert!(composer.history_search.is_none());
    assert_eq!(draft(&composer), "question alpha");
    assert!(
        composer.drain_intents().is_empty(),
        "accepting a match does not submit it"
    );
    press(&mut composer, KeyCode::Enter);
    assert_eq!(
        composer.drain_intents(),
        vec![Intent::Submit("question alpha".into())]
    );
}

#[test]
fn history_persists_to_the_next_composer() {
    let state = tempfile::tempdir().unwrap();
    let path = default_history_path(state.path());

    let mut first = composer();
    first.enable_persistent_history(path.clone());
    submit(&mut first, "remember this prompt");
    drop(first);

    let mut second = composer();
    second.enable_persistent_history(path);
    assert!(second.is_empty(), "a new run starts with a clean draft");
    press(&mut second, KeyCode::Up);
    assert_eq!(draft(&second), "remember this prompt");
}

#[test]
fn question_mark_is_literal_and_f1_toggles_key_help() {
    let mut composer = composer();
    press(&mut composer, KeyCode::F(1));
    assert!(composer.shortcut_overlay_visible());
    press(&mut composer, KeyCode::F(1));
    assert!(!composer.shortcut_overlay_visible());

    press(&mut composer, KeyCode::F(1));
    type_text(&mut composer, "?");
    assert_eq!(draft(&composer), "?");
    assert!(
        !composer.shortcut_overlay_visible(),
        "typing dismisses the help"
    );
}

#[test]
fn vim_mode_edits_modally_and_turning_it_off_restores_plain_typing() {
    let mut composer = composer();
    composer.set_vim_enabled(true);

    // Normal mode first: `i` enters Insert, Esc returns to Normal.
    type_text(&mut composer, "iabc");
    assert_eq!(draft(&composer), "abc");
    press(&mut composer, KeyCode::Esc);
    type_text(&mut composer, "0x");
    assert_eq!(draft(&composer), "bc");
    type_text(&mut composer, "lx");
    assert_eq!(draft(&composer), "b");

    type_text(&mut composer, "i");
    ctrl(&mut composer, 'e');
    ctrl(&mut composer, 'u');
    assert_eq!(draft(&composer), "");

    composer.set_vim_enabled(false);
    type_text(&mut composer, "hello");
    press(&mut composer, KeyCode::Esc);
    type_text(&mut composer, "x");
    assert_eq!(draft(&composer), "hellox");
    assert!(composer.drain_intents().is_empty());
}

#[test]
fn vim_undo_and_redo_restore_composer_text() {
    let mut composer = composer();
    composer.set_vim_enabled(true);
    type_text(&mut composer, "iabc");
    press(&mut composer, KeyCode::Esc);
    type_text(&mut composer, "0x");
    assert_eq!(draft(&composer), "bc");
    type_text(&mut composer, "u");
    assert_eq!(draft(&composer), "abc");
    ctrl(&mut composer, 'r');
    assert_eq!(draft(&composer), "bc");
}

#[test]
fn ctrl_g_hands_the_draft_to_an_editor_and_its_text_replaces_it() {
    let mut composer = composer();
    type_text(&mut composer, "will be replaced");
    ctrl(&mut composer, 'g');
    assert_eq!(
        composer.drain_intents(),
        vec![Intent::OpenExternalEditor("will be replaced".into())]
    );

    // The host loads what the editor saved.
    composer.set_text("text from the external editor");
    press(&mut composer, KeyCode::Enter);
    assert_eq!(
        composer.drain_intents(),
        vec![Intent::Submit("text from the external editor".into())]
    );
}

#[test]
fn double_escape_on_an_empty_idle_composer_asks_for_the_picker() {
    let mut composer = composer();
    press(&mut composer, KeyCode::Esc);
    assert!(composer.drain_intents().is_empty());
    press(&mut composer, KeyCode::Esc);
    assert_eq!(composer.drain_intents(), vec![Intent::OpenPicker]);
}

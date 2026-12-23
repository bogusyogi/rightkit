//! The paste result, read from a private named pasteboard. The user's own clipboard is never opened.
#![cfg(target_os = "macos")]

use rightkit_tauri_shell::clipboard::{
    named_board_refusal, take_item_from_with, write, Board, ClipboardContent, ClipboardItem,
    ClipboardOptions, ClipboardPolicy,
};
use rightkit_tauri_shell::PathBroker;
use std::path::Path;

const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0,
    0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

fn board(kind: &str) -> Board {
    Board::Named(format!("rightkit-test-{}-{kind}", std::process::id()))
}

fn paste(board: &Board, temp: &Path) -> Result<ClipboardItem, String> {
    take_item_from_with(
        board,
        &PathBroker::default(),
        temp,
        ClipboardPolicy::default(),
        &ClipboardOptions::default(),
    )
    .map_err(|error| error.message().to_string())
}

#[test]
fn a_copied_file_pastes_as_that_file() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().canonicalize().unwrap().join("copied.txt");
    std::fs::write(&file, "copied").unwrap();
    let board = board("file");
    let mut content = ClipboardContent::default();
    content.files.push(file.to_string_lossy().into_owned());
    write(&board, &content).unwrap();
    let pasted = serde_json::to_value(paste(&board, temp.path()).unwrap()).unwrap();
    assert_eq!(pasted["kind"], "files");
    assert!(
        pasted.to_string().contains(&*file.to_string_lossy()),
        "{pasted}"
    );
}

#[test]
fn a_copied_picture_pastes_as_a_temporary_png() {
    let temp = tempfile::tempdir().unwrap();
    let board = board("picture");
    let content = ClipboardContent {
        png: Some(PNG.to_vec()),
        ..ClipboardContent::default()
    };
    write(&board, &content).unwrap();
    let pasted = serde_json::to_value(paste(&board, temp.path()).unwrap()).unwrap();
    assert_eq!(pasted["kind"], "image");
    let saved = std::fs::read(pasted["path"].as_str().unwrap()).unwrap();
    assert!(saved.starts_with(&PNG[..8]));
}

#[test]
fn an_empty_board_pastes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let pasted = paste(&board("empty"), temp.path()).unwrap();
    assert!(matches!(pasted, ClipboardItem::None), "{pasted:?}");
}

#[test]
fn a_system_board_name_is_refused_for_paste_and_for_copy() {
    let temp = tempfile::tempdir().unwrap();
    for name in ["Apple CFPasteboard general", "apple cfpasteboard drag", ""] {
        // First: if this rule broke, the calls below would reach the user's own clipboard.
        assert!(named_board_refusal(name).is_some(), "{name:?}");
        let board = Board::Named(name.to_string());
        assert!(paste(&board, temp.path()).is_err(), "{name:?}");
        assert!(
            write(&board, &ClipboardContent::default()).is_err(),
            "{name:?}"
        );
    }
}

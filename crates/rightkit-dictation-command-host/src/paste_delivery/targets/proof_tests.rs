#![cfg(target_os = "windows")]

use rightkit_automation::desktop::uia_worker::{Rules, TextProof};

fn rules() -> Rules {
    Rules {
        collapse_line_break_runs: rightkit_automation::desktop::collapse_line_break_runs,
        insertion_attributable: rightkit_transcript_library::delivery::insertion_attributable,
        terminal_grid_insertion_attributable:
            rightkit_transcript_library::delivery::terminal_grid_insertion_attributable,
        web_area_editor_is_bindable:
            rightkit_transcript_library::delivery::web_area_editor_is_bindable,
    }
}

fn rows(scope: i32, text: &str) -> TextProof {
    TextProof {
        value: None,
        document: None,
        terminal_rows: Some(text.to_owned()),
        terminal_scope_runtime_id: Some(vec![scope]),
        terminal_scope_native_window_handle: Some(42),
    }
}

#[test]
fn terminal_proof_requires_same_scope_identity() {
    let confirms =
        |before: TextProof, after: TextProof| before.confirms(&after, "pasted", &rules());
    assert!(confirms(rows(1, "before"), rows(1, "before pasted")));
    assert!(!confirms(rows(1, "before"), rows(2, "before pasted")));
    assert!(!confirms(
        rows(1, "before pasted"),
        rows(1, "before pasted again")
    ));
}

#[test]
fn readback_uses_canonical_line_breaks() {
    let before = rows(1, "first\nsecond");
    let after = rows(1, "first\n\nsecond\npasted");
    assert!(before.confirms(&after, "pasted", &rules()));
}

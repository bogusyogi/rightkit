use super::*;
use crate::playlist_batch::{PlaylistErr, PlaylistLister};
use crate::profile_batch::{ListErr, ProfileLister};
use rightkit_ingest_protocol::{
    duplicate_rejection_text, parse_duplicate_rejection, DuplicateSubmission, LicenseTier,
    MediaAction,
};
use rightkit_media_fetch::detect::ProfileKind;

fn install_host() {
    crate::test_host::install_test_host();
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|p| p.to_string()).collect()
}

/// A path under the temp folder, not created: the parser never touches it.
fn absolute(name: &str) -> String {
    std::env::temp_dir()
        .join(name)
        .to_string_lossy()
        .into_owned()
}

struct Fake(Vec<&'static str>);

impl ProfileLister for Fake {
    fn list(
        &self,
        _: ProfileKind,
        _: &str,
        _: usize,
        _: &dyn Fn() -> bool,
    ) -> Result<Vec<String>, ListErr> {
        Ok(self.0.iter().map(|s| s.to_string()).collect())
    }
}

struct FakePlaylist(Vec<&'static str>);

impl PlaylistLister for FakePlaylist {
    fn list(&self, _: &str, _: usize, _: &dyn Fn() -> bool) -> Result<Vec<String>, PlaylistErr> {
        Ok(self.0.iter().map(|s| s.to_string()).collect())
    }
}

#[test]
fn empty_playlist_expansion_is_a_typed_error() {
    install_host();
    let lister = FakePlaylist(vec![]);
    let inputs = argv(&["https://www.youtube.com/@someone"]);
    let err = expand_playlist_inputs(&inputs, None, &lister).unwrap_err();
    assert_eq!(err.0, "playlist_empty");
}

#[test]
fn without_the_flag_extract_still_downloads() {
    let args = parse_args(&argv(&["https://www.instagram.com/p/AAA/"])).unwrap();
    assert!(!args.images);
    assert_eq!(
        extract_spec(&args).action,
        rightkit_ingest_protocol::MediaAction::Download
    );
}

#[test]
fn profile_inputs_expand_to_capped_post_links_and_others_pass_through() {
    install_host();
    let lister = Fake(vec![
        "https://www.instagram.com/p/AAA/",
        "https://www.instagram.com/p/BBB/",
        "https://www.instagram.com/p/CCC/",
    ]);
    let inputs = argv(&[
        "https://www.instagram.com/some.user/",
        "https://www.instagram.com/p/ZZZ/",
    ]);
    let out = expand_profile_inputs(&inputs, Some(2), &lister, true).unwrap();
    assert_eq!(
        out,
        argv(&[
            "https://www.instagram.com/p/AAA/",
            "https://www.instagram.com/p/BBB/",
            "https://www.instagram.com/p/ZZZ/",
        ])
    );
}

#[test]
fn a_missing_or_relative_value_is_invalid() {
    install_host();
    assert_eq!(
        workspace_flag(&argv(&["--workspace"])),
        WorkspaceFlag::Invalid
    );
    assert_eq!(
        workspace_flag(&argv(&["--workspace", "relative/dir", "x"])),
        WorkspaceFlag::Invalid
    );
}

#[test]
fn playlist_inputs_expand_to_capped_video_links_and_others_pass_through() {
    install_host();
    let lister = FakePlaylist(vec![
        "https://www.youtube.com/watch?v=a",
        "https://www.youtube.com/watch?v=b",
        "https://www.youtube.com/watch?v=c",
    ]);
    let inputs = argv(&[
        "https://www.youtube.com/playlist?list=PL1",
        "https://youtu.be/zzz",
    ]);
    let out = expand_playlist_inputs(&inputs, Some(2), &lister).unwrap();
    assert_eq!(
        out,
        argv(&[
            "https://www.youtube.com/watch?v=a",
            "https://www.youtube.com/watch?v=b",
            "https://youtu.be/zzz",
        ])
    );
}

#[test]
fn limit_parses_and_rejects_zero_and_garbage() {
    install_host();
    let args = parse_args(&argv(&[
        "--images",
        "--limit",
        "12",
        "https://www.instagram.com/some.user/",
    ]))
    .unwrap();
    assert_eq!(args.limit, Some(12));
    assert!(parse_args(&argv(&["--limit", "0", "x"])).is_err());
    assert!(parse_args(&argv(&["--limit", "abc", "x"])).is_err());
    assert!(parse_args(&argv(&["--limit"])).is_err());
}

#[test]
fn run_state_removal_takes_store_sidecars_and_locks() {
    let root = tempfile::tempdir().unwrap();
    let state_dir = root.path().join("cli-runs");
    std::fs::create_dir_all(state_dir.join("queue-1.locks")).unwrap();
    for name in [
        "queue-1.json",
        "queue-1.json.tmp",
        "queue-1.sqlite",
        "queue-1.sqlite-wal",
        "queue-1.sqlite-shm",
        "queue-1.sqlite-journal",
        "queue-2.sqlite",
    ] {
        std::fs::write(state_dir.join(name), b"x").unwrap();
    }
    std::fs::write(state_dir.join("queue-1.locks").join("job.lock"), b"x").unwrap();

    remove_run_state(&state_dir.join("queue-1.json"));

    let leftovers: Vec<String> = std::fs::read_dir(&state_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(leftovers, vec!["queue-2.sqlite".to_string()]);
}

#[test]
fn one_absolute_workspace_is_the_one_the_parser_uses() {
    let dir = absolute("sr-workspace-one");
    let args = argv(&["--workspace", &dir, "https://example.com/a"]);
    assert_eq!(
        workspace_flag(&args),
        WorkspaceFlag::One(PathBuf::from(&dir))
    );
    assert_eq!(
        parse_args(&args).unwrap().workspace,
        Some(PathBuf::from(&dir))
    );
}

#[test]
fn no_flag_is_absent_and_a_flag_after_the_separator_is_an_input() {
    assert_eq!(
        workspace_flag(&argv(&["https://example.com/a"])),
        WorkspaceFlag::Absent
    );
    assert_eq!(
        workspace_flag(&argv(&["--", "--workspace", "x"])),
        WorkspaceFlag::Absent
    );
}

#[test]
fn images_flag_parses_and_maps_to_the_images_action() {
    let args = parse_args(&argv(&["--images", "https://www.instagram.com/p/AAA/"])).unwrap();
    assert!(args.images);
    assert_eq!(args.limit, None);
    let spec = extract_spec(&args);
    assert_eq!(spec.action, MediaAction::Images);
    assert!(spec.video.is_none() && spec.audio.is_none());
}

#[test]
fn headless_pro_gate_refuses_free_extract_and_allows_pro_dry_run_doctor() {
    install_host();
    assert_eq!(
        headless_pro_gate("extract", false, LicenseTier::Free),
        Err("extract_needs_pro".to_string())
    );
    assert_eq!(
        headless_pro_gate("transcribe", false, LicenseTier::Free),
        Err("transcribe_needs_pro".to_string())
    );
    assert_eq!(
        headless_pro_gate("extract", false, LicenseTier::Pro),
        Ok(())
    );
    assert_eq!(
        headless_pro_gate("extract", true, LicenseTier::Free),
        Ok(())
    );
    assert_eq!(
        headless_pro_gate("doctor", false, LicenseTier::Free),
        Ok(())
    );
}

#[test]
fn a_repeated_workspace_is_refused_by_the_pin_and_the_parser_alike() {
    install_host();
    let (a, b) = (absolute("sr-workspace-a"), absolute("sr-workspace-b"));
    let args = argv(&[
        "--workspace",
        &a,
        "--workspace",
        &b,
        "https://example.com/a",
    ]);
    assert_eq!(workspace_flag(&args), WorkspaceFlag::Invalid);
    let error = parse_args(&args).unwrap_err();
    assert_eq!(error, "workspace_given_twice");
    // the same directory twice is still a repeat
    let same = argv(&[
        "--workspace",
        &a,
        "--workspace",
        &a,
        "https://example.com/a",
    ]);
    assert_eq!(workspace_flag(&same), WorkspaceFlag::Invalid);
    assert!(parse_args(&same).is_err());
}

#[test]
fn profile_expansion_needs_pro() {
    install_host();
    let lister = Fake(vec!["https://www.instagram.com/p/AAA/"]);
    let profile = argv(&["https://www.instagram.com/some.user/"]);
    assert_eq!(
        expand_profile_inputs(&profile, None, &lister, false)
            .unwrap_err()
            .0,
        "license_required"
    );
    let tiktok = argv(&["https://www.tiktok.com/@some.user"]);
    assert_eq!(
        expand_profile_inputs(&tiktok, None, &lister, false)
            .unwrap_err()
            .0,
        "license_required"
    );
}

#[test]
fn images_jobs_skip_transcript_reading() {
    assert!(skips_transcript(MediaAction::Images));
    assert!(skips_transcript(MediaAction::Download));
    assert!(!skips_transcript(MediaAction::Transcribe));
}

#[test]
fn json_request_images_action_becomes_the_flag() {
    let request: JsonRequest = serde_json::from_str(
        r#"{"command":"extract","input":"https://www.instagram.com/p/AAA/","media":{"action":"images"},"limit":5}"#,
    )
    .unwrap();
    let (args, _) = request_args(request).unwrap();
    assert!(args.contains(&"--images".to_string()));
    let at = args.iter().position(|a| a == "--limit").unwrap();
    assert_eq!(args[at + 1], "5");
}

fn sign_in(profile_dir: Option<String>, cookies: Option<String>) -> Option<AuthStateSnapshot> {
    Some(AuthStateSnapshot {
        platform: Some("x".into()),
        profile_dir,
        exported_cookies_path: cookies,
        ..Default::default()
    })
}

#[test]
fn a_request_on_standard_input_can_carry_a_sign_in() {
    let folder = std::env::temp_dir().to_string_lossy().into_owned();
    let request: JsonRequest = serde_json::from_value(serde_json::json!({
        "command": "transcribe",
        "input": "https://x.com/a/status/1",
        "auth": { "platform": "x", "profile_dir": folder },
    }))
    .unwrap();
    let auth = request_sign_in(request.auth, true).unwrap();
    assert_eq!(auth.platform.as_deref(), Some("x"));
    assert_eq!(auth.profile_dir.as_deref(), Some(folder.as_str()));
    assert!(auth.profile_present && !auth.exported_cookies_present);
}

#[test]
fn a_sign_in_is_refused_in_an_argument_and_with_a_path_that_is_not_there() {
    let folder = std::env::temp_dir().to_string_lossy().into_owned();
    assert!(request_sign_in(sign_in(Some(folder.clone()), None), false).is_err());
    assert!(request_sign_in(sign_in(Some("profile".into()), None), true).is_err());
    assert!(request_sign_in(sign_in(Some(absolute("no-such-profile")), None), true).is_err());
    assert!(request_sign_in(sign_in(None, Some(folder)), true).is_err());
    assert!(request_sign_in(sign_in(None, None), true).is_err());
}

#[test]
fn a_request_without_a_sign_in_runs_signed_out() {
    let auth = request_sign_in(None, false).unwrap();
    assert!(auth.platform.is_none() && auth.profile_dir.is_none());
}

#[test]
fn engine_duplicate_rejection_is_recognised_so_it_is_not_a_failure() {
    install_host();
    // The CLI skips (does not count) exactly the rejections the engine encodes as duplicates;
    // any other submit error still fails the run.
    let encoded = duplicate_rejection_text(&DuplicateSubmission {
        input: "https://example.com/a".into(),
        existing_job_id: "job-1".into(),
    });
    let found = parse_duplicate_rejection(&encoded).expect("duplicate");
    assert_eq!(
        duplicate_skip_line(&found.input),
        "already_queued: https://example.com/a"
    );
    assert!(parse_duplicate_rejection("queue worker is not running").is_none());
}

//! `<program> transcribe` (#309): argv parsing, format rendering and the exit-code map.
//! Pure functions only: no model, no speech service, no process spawn.

use std::ffi::OsString;
use std::path::PathBuf;

use rightkit_dictation_runtime::cli::{
    classify, parse, render, CliError, Command, Format, TranscribeArgs, EXIT_CANCELLED, EXIT_INPUT,
    EXIT_NO_MODEL, EXIT_OTHER, EXIT_SERVICE, EXIT_USAGE,
};
use rightkit_speech_client::{ClientError, FileTranscript, FileTranscriptResult, TimedWord};

fn argv(parts: &[&str]) -> Vec<OsString> {
    parts.iter().map(OsString::from).collect()
}

fn parsed(parts: &[&str]) -> Result<Command, CliError> {
    parse(&argv(parts)).expect("a CLI invocation")
}

fn transcribe(file: &str, format: Format, out: Option<&str>) -> Command {
    Command::Transcribe(TranscribeArgs {
        files: vec![PathBuf::from(file)],
        list: None,
        format,
        out: out.map(PathBuf::from),
    })
}

#[test]
fn other_engine_roles_are_not_cli_invocations() {
    for first in [
        "--speech-service",
        "calibrate",
        "calibrate-route",
        "prepare-whisper",
    ] {
        assert!(parse(&argv(&[first])).is_none(), "{first}");
    }
    assert!(parse(&[]).is_none());
}

#[test]
fn help_and_version_forms() {
    for parts in [
        &["--help"][..],
        &["-h"],
        &["help"],
        &["help", "transcribe"],
        &["transcribe", "--help"],
        &["transcribe", "a.wav", "-h"],
    ] {
        assert_eq!(parsed(parts), Ok(Command::Help), "{parts:?}");
    }
    assert_eq!(parsed(&["--version"]), Ok(Command::Version));
}

#[test]
fn transcribe_defaults_to_txt_on_stdout() {
    assert_eq!(
        parsed(&["transcribe", "a.opus"]),
        Ok(transcribe("a.opus", Format::Txt, None))
    );
}

#[test]
fn transcribe_flags_in_any_order_and_equals_form() {
    assert_eq!(
        parsed(&[
            "transcribe",
            "--format",
            "json",
            "a.opus",
            "--out",
            "o.json"
        ]),
        Ok(transcribe("a.opus", Format::Json, Some("o.json")))
    );
    assert_eq!(
        parsed(&["transcribe", "a.opus", "--format=srt", "--out=o.srt"]),
        Ok(transcribe("a.opus", Format::Srt, Some("o.srt")))
    );
    assert_eq!(
        parsed(&["transcribe", "--format", "vtt", "a b.opus"]),
        Ok(transcribe("a b.opus", Format::Vtt, None))
    );
}

#[test]
fn exit_code_values_are_the_documented_contract() {
    assert_eq!(
        [
            EXIT_OTHER,
            EXIT_USAGE,
            EXIT_INPUT,
            EXIT_NO_MODEL,
            EXIT_SERVICE,
            EXIT_CANCELLED
        ],
        [1, 2, 3, 4, 5, 130]
    );
}

fn engine(code: &str, message: &str) -> ClientError {
    ClientError::Engine {
        code: code.into(),
        message: message.into(),
    }
}

#[test]
fn client_errors_map_to_exit_codes() {
    let code = |error: ClientError| classify(&error).exit_code();
    // 3: input missing or unreadable, including the typed privacy denial.
    assert_eq!(
        code(ClientError::InputUnreadable {
            path: "/x".into(),
            message: "denied".into()
        }),
        EXIT_INPUT
    );
    assert_eq!(code(engine("E_PERMISSION", "E_PERMISSION: no")), EXIT_INPUT);
    assert_eq!(code(engine("E_ENGINE", "file not found: /x")), EXIT_INPUT);
    assert_eq!(
        code(ClientError::StageLimitExceeded {
            path: "/x".into(),
            bytes: 2,
            limit: 1
        }),
        EXIT_INPUT
    );
    // 4: no model.
    assert_eq!(
        code(engine("E_ENGINE", "missing model artifact: /m/config.json")),
        EXIT_NO_MODEL
    );
    // 5: service busy, timed out, gone, unsupported.
    for error in [
        ClientError::NoService,
        ClientError::NoLiveHost,
        ClientError::HandoffRetry,
        ClientError::HostGone,
        ClientError::Timeout,
        ClientError::Unsupported("x".into()),
        ClientError::ProtocolMismatch { major: 9 },
        ClientError::Refused { reason: "x".into() },
        engine("model_lease_unavailable", "busy"),
        engine("E_QUEUE_FULL", "full"),
    ] {
        assert_eq!(code(error.clone()), EXIT_SERVICE, "{error:?}");
    }
    // 1: any other engine or I/O error.
    assert_eq!(code(engine("E_ENGINE", "decode failed")), EXIT_OTHER);
    assert_eq!(code(ClientError::Io("pipe".into())), EXIT_OTHER);
    // 130: cancelled.
    assert_eq!(code(ClientError::Cancelled), EXIT_CANCELLED);
}

fn result(engine: &str, words: Vec<TimedWord>) -> FileTranscriptResult {
    FileTranscriptResult {
        transcript: FileTranscript {
            text: "hello world  ".into(),
            srt: "1\n00:00:00,000 --> 00:00:01,000\nhello world\n".into(),
            vtt: "WEBVTT\n\n".into(),
            words,
        },
        engine: Some(engine.into()),
        language: Some("en".into()),
    }
}

fn words() -> Vec<TimedWord> {
    vec![
        TimedWord::new("hello", 0, 400),
        TimedWord::new("world", 400, 900),
    ]
}

#[test]
fn render_txt_trims_and_ends_with_one_newline() {
    let text = render(
        &result("example-engine/0.1.0/parakeet", vec![]),
        Format::Txt,
    )
    .unwrap();
    assert_eq!(text, "hello world\n");
}

#[test]
fn render_json_carries_words_and_engine() {
    let text = render(
        &result("example-engine/0.1.0/parakeet", words()),
        Format::Json,
    )
    .unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["text"], "hello world  ");
    assert_eq!(value["words"][1]["text"], "world");
    assert_eq!(value["words"][1]["start_ms"], 400);
    assert_eq!(value["engine"], "example-engine/0.1.0/parakeet");
    assert_eq!(value["language"], "en");
}

#[test]
fn render_srt_and_vtt_pass_the_service_text_through() {
    let r = result("example-engine/0.1.0/parakeet", words());
    assert_eq!(render(&r, Format::Srt).unwrap(), r.transcript.srt);
    assert_eq!(render(&r, Format::Vtt).unwrap(), r.transcript.vtt);
}

#[test]
fn timed_formats_refuse_a_whisper_host_but_txt_works() {
    let whisper = result("example-engine/0.1.0/whisper", vec![]);
    for format in [Format::Srt, Format::Vtt, Format::Json] {
        let error = render(&whisper, format).expect_err("needs word timings");
        assert_eq!(error.exit_code(), EXIT_SERVICE, "{format:?}");
    }
    assert!(render(&whisper, Format::Txt).is_ok());
}

#[test]
fn timed_formats_refuse_text_without_words() {
    let bare = result("example-engine/0.1.0/parakeet", vec![]);
    assert_eq!(
        render(&bare, Format::Json).unwrap_err().exit_code(),
        EXIT_SERVICE
    );
}

fn transcribe_args(parts: &[&str]) -> Result<TranscribeArgs, CliError> {
    match parsed(parts)? {
        Command::Transcribe(args) => Ok(args),
        other => panic!("not a transcribe command: {other:?}"),
    }
}

#[test]
fn one_file_parses_as_before() {
    let args = transcribe_args(&["transcribe", "a.wav"]).unwrap();
    assert_eq!(args.files, vec![PathBuf::from("a.wav")]);
    assert_eq!(args.list, None);
    assert_eq!(args.format, Format::Txt);
}

#[test]
fn several_files_and_a_list_parse() {
    let args = transcribe_args(&[
        "transcribe",
        "a.wav",
        "b.wav",
        "--list",
        "more.txt",
        "--format=json",
        "--out",
        "dir",
    ])
    .unwrap();
    assert_eq!(
        args.files,
        vec![PathBuf::from("a.wav"), PathBuf::from("b.wav")]
    );
    assert_eq!(args.list, Some(PathBuf::from("more.txt")));
    assert_eq!(args.format, Format::Json);
    assert_eq!(args.out, Some(PathBuf::from("dir")));
}

#[test]
fn a_list_alone_is_enough() {
    let args = transcribe_args(&["transcribe", "--list=all.txt"]).unwrap();
    assert!(args.files.is_empty());
    assert_eq!(args.list, Some(PathBuf::from("all.txt")));
}

#[test]
fn no_input_is_a_usage_error() {
    assert!(matches!(
        transcribe_args(&["transcribe", "--format", "json"]),
        Err(CliError::Usage(_))
    ));
}

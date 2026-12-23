#![cfg(unix)]

use super::fake_binary::FakeBinary;
use super::*;

fn fake(dir: &std::path::Path, body: &str) -> FakeBinary {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("fake-ffmpeg");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    FakeBinary::unverified(path)
}

fn options(sample_rate: u32, channels: u32) -> DecodeOptions {
    DecodeOptions {
        sample_rate,
        channels,
        max_duration: None,
        audio_stream_index: None,
        cancel: CancellationToken::new(),
        timeout: Some(Duration::from_secs(20)),
    }
}

#[test]
fn decoded_bytes_become_little_endian_f32_samples_and_the_arguments_request_them() {
    let dir = tempfile::tempdir().unwrap();
    // Refuses to answer unless the argument vector asks for raw f32 on stdout.
    let bin = fake(
        dir.path(),
        r#"case " $* " in *" f32le "*) ;; *) exit 3;; esac
case " $* " in *" pipe:1 "*) ;; *) exit 4;; esac
case " $* " in *" -vn "*) ;; *) exit 5;; esac
printf '\000\000\200\077\000\000\000\300'"#, // 1.0f32 then -2.0f32, little-endian
    );
    let samples = decode_pcm_f32(&bin, Path::new("in.wav"), &options(16_000, 1)).unwrap();
    assert_eq!(samples, vec![1.0, -2.0]);
}

#[test]
fn a_partial_sample_is_an_error_and_zero_formats_are_refused_up_front() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake(dir.path(), "printf 'abc'");
    let result = decode_pcm_f32(&bin, Path::new("in.wav"), &options(16_000, 1));
    assert!(matches!(result, Err(RunError::Io(e)) if e.kind() == io::ErrorKind::InvalidData));
    let refused = decode_pcm_f32(&bin, Path::new("in.wav"), &options(0, 1));
    assert!(matches!(refused, Err(RunError::Io(e)) if e.kind() == io::ErrorKind::InvalidInput));
    assert!(decode_pcm_f32(&bin, Path::new("in.wav"), &options(16_000, 0)).is_err());
}

//! Qualifies one FFmpeg build: text rendering, overlay and xfade, the host H.264 and AAC
//! encoders, two-pass loudnorm, the timeline filters, HDR to SDR, and seek exactness.
//!
//! Runs only for a build named by `RIGHTKIT_QUALIFY_FFMPEG` and `RIGHTKIT_QUALIFY_FFPROBE`; the
//! first test also needs `RIGHTKIT_QUALIFY_FONT`, a TTF or OTF for drawtext.
//! `RIGHTKIT_QUALIFY_OUT` keeps the media and `evidence.json`; without it they are temporary.
//! Naming a build is opt-in, so `RIGHTKIT_REQUIRE_ASSETS` does not require one.

use std::path::{Path, PathBuf};
use std::process::Command;

use rightkit_ffmpeg::ebur128::parse_ebur128_summary;
use rightkit_ffmpeg::loudnorm::{loudnorm_filter, parse_loudnorm, LoudnessTarget};
use rightkit_ffmpeg::EncoderInventory;
use serde_json::{json, Value};

const H264: &str = if cfg!(target_os = "macos") {
    "h264_videotoolbox"
} else {
    "h264_mf"
};

struct Build {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    out: PathBuf,
    _scratch: Option<tempfile::TempDir>,
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(|value| std::path::absolute(value).unwrap())
}

fn build_under_test(part: &str) -> Option<Build> {
    let (Some(ffmpeg), Some(ffprobe)) = (
        env_path("RIGHTKIT_QUALIFY_FFMPEG"),
        env_path("RIGHTKIT_QUALIFY_FFPROBE"),
    ) else {
        eprintln!(
            "SKIP {part}: no build named (RIGHTKIT_QUALIFY_FFMPEG and RIGHTKIT_QUALIFY_FFPROBE)"
        );
        return None;
    };
    let (out, scratch) = match env_path("RIGHTKIT_QUALIFY_OUT") {
        Some(kept) => (kept.join(part), None),
        None => {
            let scratch = tempfile::tempdir().unwrap();
            (scratch.path().to_path_buf(), Some(scratch))
        }
    };
    std::fs::create_dir_all(&out).unwrap();
    Some(Build {
        ffmpeg,
        ffprobe,
        out,
        _scratch: scratch,
    })
}

struct Run {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: String,
}

impl Run {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

fn run(program: &Path, cwd: &Path, args: &[&str]) -> Run {
    let output = Command::new(program)
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("cannot start {}: {error}", program.display()));
    Run {
        code: output.status.code(),
        stdout: output.stdout,
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn tail(text: &str) -> String {
    let skip = text.chars().count().saturating_sub(1200);
    text.chars().skip(skip).collect()
}

fn sha256(file: &Path) -> String {
    rightkit_fs::digest::sha256_file(file).unwrap()
}

fn stream<'a>(output: &'a Value, kind: &str) -> &'a Value {
    output["ffprobe"]["streams"]
        .as_array()
        .and_then(|streams| streams.iter().find(|s| s["codec_type"] == kind))
        .unwrap_or(&Value::Null)
}

struct Steps<'a> {
    build: &'a Build,
    records: Vec<Value>,
}

impl Steps<'_> {
    /// Runs one FFmpeg command. `check` judges it only when it exited 0 and wrote every output.
    fn step(
        &mut self,
        name: &str,
        args: &[&str],
        outputs: &[&str],
        check: impl FnOnce(&Run, &[Value]) -> (bool, Value),
    ) -> Run {
        let build = self.build;
        let mut command = vec!["-hide_banner", "-y"];
        command.extend_from_slice(args);
        let result = run(&build.ffmpeg, &build.out, &command);
        let mut written = true;
        let outputs: Vec<Value> = outputs
            .iter()
            .map(|file| {
                let path = build.out.join(file);
                let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                if bytes == 0 {
                    written = false;
                    return json!({ "file": file, "missing": true });
                }
                let probe = run(
                    &build.ffprobe,
                    &build.out,
                    &[
                        "-v",
                        "error",
                        "-show_format",
                        "-show_streams",
                        "-of",
                        "json",
                        file,
                    ],
                );
                let probe: Value = serde_json::from_slice(&probe.stdout)
                    .unwrap_or_else(|_| json!({ "error": probe.stderr }));
                json!({ "file": file, "bytes": bytes, "sha256": sha256(&path), "ffprobe": probe })
            })
            .collect();
        let (pass, checks) = if result.code == Some(0) && written {
            check(&result, &outputs)
        } else {
            (false, Value::Null)
        };
        eprintln!("{}  {name}", if pass { "PASS" } else { "FAIL" });
        self.records.push(json!({
            "name": name,
            "command": command,
            "exitCode": result.code,
            "stderrTail": tail(&result.stderr),
            "outputs": outputs,
            "checks": checks,
            "pass": pass,
        }));
        result
    }
}

#[test]
fn the_named_build_renders_encodes_and_normalises() {
    let Some(build) = build_under_test("qualify") else {
        return;
    };
    let font = env_path("RIGHTKIT_QUALIFY_FONT")
        .expect("RIGHTKIT_QUALIFY_FONT names the TTF or OTF that drawtext uses");
    // drawtext takes the font by a relative path, so no drive letter needs escaping.
    std::fs::copy(&font, build.out.join("font.ttf")).unwrap();
    let build = &build;
    let mut steps = Steps {
        build,
        records: Vec::new(),
    };

    steps.step(
        "drawtext-png",
        &[
            "-f", "lavfi", "-i", "color=c=black:s=800x240:d=1",
            "-vf",
            "drawtext=fontfile=font.ttf:text='RightKit Qualify 0123':fontcolor=white:fontsize=56:x=(w-text_w)/2:y=(h-text_h)/2",
            "-frames:v", "1", "drawtext.png",
        ],
        &["drawtext.png"],
        |_, _| {
            // Bright pixels exist (the text was drawn) and most of the frame stays black.
            let stats = run(
                &build.ffmpeg,
                &build.out,
                &[
                    "-hide_banner", "-i", "drawtext.png",
                    "-vf", "signalstats,metadata=print:file=-", "-f", "null", "-",
                ],
            )
            .text();
            let grab = |key: &str| -> f64 {
                stats
                    .split_once(&format!("lavfi.signalstats.{key}="))
                    .and_then(|(_, rest)| rest.split_whitespace().next())
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(f64::NAN)
            };
            let (ymax, yavg) = (grab("YMAX"), grab("YAVG"));
            (
                ymax > 200.0 && yavg > 2.0 && yavg < 60.0,
                json!({ "YMAX": ymax, "YAVG": yavg }),
            )
        },
    );

    steps.step(
        "overlay-xfade-mp4",
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=640x360:r=30:d=2",
            "-f",
            "lavfi",
            "-i",
            "smptebars=s=640x360:r=30:d=2",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=120x60:r=30:d=3",
            "-filter_complex",
            "[0:v][1:v]xfade=transition=fade:duration=0.5:offset=1.5[x];[x][2:v]overlay=10:10[v]",
            "-map",
            "[v]",
            "-c:v",
            H264,
            "-b:v",
            "4M",
            "-pix_fmt",
            "yuv420p",
            "-t",
            "3.5",
            "overlay_xfade.mp4",
        ],
        &["overlay_xfade.mp4"],
        |_, outputs| {
            let video = stream(&outputs[0], "video");
            let duration: f64 = outputs[0]["ffprobe"]["format"]["duration"]
                .as_str()
                .and_then(|value| value.parse().ok())
                .unwrap_or(f64::NAN);
            (
                video["codec_name"] == "h264"
                    && video["width"] == 640
                    && duration > 3.3
                    && duration < 3.7,
                json!({ "durationSeconds": duration }),
            )
        },
    );

    let h264_and_aac = |_: &Run, outputs: &[Value]| {
        let video = stream(&outputs[0], "video")["codec_name"].clone();
        let audio = stream(&outputs[0], "audio")["codec_name"].clone();
        (
            video == "h264" && audio == "aac",
            json!({ "video": video, "audio": audio }),
        )
    };
    steps.step(
        "h264-encode",
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=1280x720:r=30:d=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
            "-c:v",
            H264,
            "-b:v",
            "4M",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            "128k",
            "-shortest",
            "h264.mp4",
        ],
        &["h264.mp4"],
        h264_and_aac,
    );

    // VideoToolbox with no software fallback on macOS. NVENC on Windows, where the build has it.
    let listing = run(&build.ffmpeg, &build.out, &["-hide_banner", "-encoders"]);
    let hardware: Option<(&str, &[&str])> = if cfg!(target_os = "macos") {
        Some(("h264_videotoolbox", &["-allow_sw", "0"]))
    } else if cfg!(windows) && EncoderInventory::parse(&listing.text()).has("h264_nvenc") {
        Some(("h264_nvenc", &["-preset", "p4"]))
    } else {
        None
    };
    if let Some((encoder, options)) = hardware {
        let mut args = vec![
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=1280x720:r=30:d=2",
            "-c:v",
            encoder,
        ];
        args.extend_from_slice(options);
        args.extend_from_slice(&["-b:v", "4M", "-pix_fmt", "yuv420p", "hw.mp4"]);
        steps.step(
            &format!("hardware-{encoder}"),
            &args,
            &["hw.mp4"],
            |_, outputs| {
                let video = stream(&outputs[0], "video");
                let frames: u64 = video["nb_frames"]
                    .as_str()
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(60);
                (
                    video["codec_name"] == "h264" && frames >= 55,
                    json!({ "frames": frames }),
                )
            },
        );
    }

    const SINE: &str = "sine=frequency=440:duration=6,volume=-23dB";
    let target = LoudnessTarget::SPEECH_EXPORT;
    let measure = loudnorm_filter(&target, None, "json");
    let first = steps.step(
        "loudnorm-pass1-measure",
        &[
            "-f", "lavfi", "-i", SINE, "-af", &measure, "-f", "null", "-",
        ],
        &[],
        |result, _| {
            let measured = parse_loudnorm(&result.stderr).ok();
            (measured.is_some(), json!({ "measured": measured }))
        },
    );
    if let Ok(measured) = parse_loudnorm(&first.stderr) {
        let apply = loudnorm_filter(&target, Some(&measured), "summary");
        steps.step(
            "loudnorm-pass2-apply",
            &[
                "-f",
                "lavfi",
                "-i",
                SINE,
                "-af",
                &apply,
                "-ar",
                "48000",
                "-c:a",
                "pcm_s16le",
                "loudnorm.wav",
            ],
            &["loudnorm.wav"],
            |_, _| {
                let meter = run(
                    &build.ffmpeg,
                    &build.out,
                    &[
                        "-hide_banner",
                        "-i",
                        "loudnorm.wav",
                        "-af",
                        "ebur128=peak=true",
                        "-f",
                        "null",
                        "-",
                    ],
                );
                let integrated =
                    parse_ebur128_summary(&meter.stderr).and_then(|s| s.integrated_lufs);
                (
                    integrated.is_some_and(|i| (i - target.integrated_lufs).abs() <= 1.0),
                    json!({ "integratedLUFS": integrated, "before": measured.input_i }),
                )
            },
        );
    }

    steps.step(
        "aac-encode",
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=1000:duration=2",
            "-c:a",
            "aac",
            "-b:a",
            "128k",
            "aac.m4a",
        ],
        &["aac.m4a"],
        |_, outputs| {
            let codec = stream(&outputs[0], "audio")["codec_name"].clone();
            (codec == "aac", json!({ "codec": codec }))
        },
    );

    // The filter vocabulary a timeline render emits, in one graph.
    steps.step(
        "timeline-filters",
        &[
            "-f", "lavfi", "-i", "testsrc2=s=1280x720:r=60:d=4",
            "-f", "lavfi", "-i", "sine=frequency=330:duration=4",
            "-f", "lavfi", "-i", "sine=frequency=550:duration=4",
            "-filter_complex",
            concat!(
                "[0:v]split=2[va][vb];",
                "[va]trim=start=0:end=1,setpts=PTS-STARTPTS,fps=30,scale=640:360:force_original_aspect_ratio=decrease,pad=640:360:(ow-iw)/2:(oh-ih)/2:black,tpad=stop_mode=clone:stop_duration=0.5[v1];",
                "[vb]trim=start=2:end=3,setpts=PTS-STARTPTS,fps=30,scale=640:360,setsar=1[v2];",
                "[v1][v2]concat=n=2:v=1:a=0[v];",
                "[1:a]asplit=2[aa][ab];",
                "[aa]atrim=start=0:end=1,asetpts=PTS-STARTPTS,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,volume=0.5,adelay=250|250[a1];",
                "[ab]atrim=start=1:end=2,asetpts=PTS-STARTPTS,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo[a2];",
                "[2:a]atrim=0:2,asetpts=PTS-STARTPTS,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo[a3];",
                "[a1][a2][a3]amix=inputs=3:duration=longest:normalize=0[a]",
            ),
            "-map", "[v]", "-map", "[a]", "-c:v", H264, "-b:v", "4M", "-pix_fmt", "yuv420p",
            "-c:a", "aac", "timeline.mp4",
        ],
        &["timeline.mp4"],
        h264_and_aac,
    );

    // PQ 10-bit BT.2020 to SDR Rec.709: linearise, tonemap, convert.
    steps.step(
        "zscale-hdr-to-sdr",
        &[
            "-f", "lavfi", "-i",
            "testsrc2=s=640x360:r=30:d=1,format=yuv420p10le,setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc",
            "-vf",
            "zscale=transfer=linear:npl=100,format=gbrpf32le,tonemap=tonemap=hable:desat=0,zscale=primaries=bt709:transfer=bt709:matrix=bt709:range=tv,format=yuv420p",
            "-c:v", H264, "-b:v", "4M", "-color_primaries", "bt709", "-color_trc", "bt709",
            "-colorspace", "bt709", "hdr_sdr.mp4",
        ],
        &["hdr_sdr.mp4"],
        |_, outputs| {
            let video = stream(&outputs[0], "video");
            (
                video["pix_fmt"] == "yuv420p"
                    && video["color_transfer"] == "bt709"
                    && video["color_primaries"] == "bt709",
                Value::Null,
            )
        },
    );

    let version = run(&build.ffmpeg, &build.out, &["-version"]).text();
    let configure: Vec<String> = run(&build.ffmpeg, &build.out, &["-hide_banner", "-buildconf"])
        .text()
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("--"))
        .map(str::to_owned)
        .collect();
    let failed: Vec<&Value> = steps
        .records
        .iter()
        .filter(|record| record["pass"] != true)
        .collect();
    let evidence = json!({
        "host": { "platform": std::env::consts::OS, "arch": std::env::consts::ARCH },
        "ffmpeg": {
            "path": build.ffmpeg,
            "version": version.lines().next(),
            "sha256": sha256(&build.ffmpeg),
            "configure": configure,
        },
        "ffprobe": { "path": build.ffprobe, "sha256": sha256(&build.ffprobe) },
        "font": { "file": font, "sha256": sha256(&font) },
        "hardwareEncoder": hardware.map(|(encoder, _)| encoder),
        "pass": failed.is_empty(),
        "steps": steps.records,
    });
    std::fs::write(
        build.out.join("evidence.json"),
        serde_json::to_string_pretty(&evidence).unwrap(),
    )
    .unwrap();
    assert!(failed.is_empty(), "not qualified: {failed:#?}");
}

const WIDTH: usize = 1920;
const HEIGHT: usize = 1080;
const FPS: u32 = 30;
/// Pixels the red marker moves per frame, and the width of the track it wraps around.
const STEP: u32 = 7;
const SPAN: u32 = 400;

/// How many frames the first frame FFmpeg returns for `args` is from frame `n`.
fn frames_off(build: &Build, args: &[&str], select: &str, n: u32) -> Option<f64> {
    let filter = format!("{select}crop={WIDTH}:2:0:{},format=rgb24", HEIGHT / 2 + 8);
    let mut command = vec!["-v", "error"];
    command.extend_from_slice(args);
    command.extend_from_slice(&["-frames:v", "1", "-vf", &filter, "-f", "rawvideo", "-"]);
    let pixels = run(&build.ffmpeg, &build.out, &command).stdout;
    let red: Vec<usize> = pixels
        .get(..WIDTH * 3)?
        .as_chunks::<3>()
        .0
        .iter()
        .enumerate()
        .filter(|(_, rgb)| rgb[0] > 150 && rgb[1] < 90 && rgb[2] < 90)
        .map(|(x, _)| x)
        .collect();
    if red.is_empty() {
        return None;
    }
    let found = red.iter().sum::<usize>() as f64 / red.len() as f64;
    let wanted = f64::from(40 + (n * STEP) % SPAN) + 7.5;
    let span = f64::from(SPAN) / f64::from(STEP);
    let off = (found - wanted) / f64::from(STEP);
    Some((off + span / 2.0).rem_euclid(span) - span / 2.0)
}

/// Seek accuracy of the host encoder's H.264: input and output seeking are reported, and picking
/// by frame number has to return that frame.
#[test]
fn the_named_build_picks_the_exact_frame_of_its_own_h264() {
    let Some(build) = build_under_test("seek") else {
        return;
    };
    let graph = format!(
        "color=c=0x182830:s={WIDTH}x{HEIGHT}:r={FPS}[bg];color=c=red:s=16x16:r={FPS}[m];\
         [bg][m]overlay=x=40+mod(n*{STEP}\\,{SPAN}):y=H/2:shortest=1[v]"
    );
    let quality: &[&str] = if H264 == "h264_mf" {
        &["-rate_control", "quality", "-quality", "95"]
    } else {
        &["-q:v", "80"]
    };
    let vbr: &[&str] = if H264 == "h264_mf" {
        &["-rate_control", "u_vbr", "-b:v", "12000k", "-g", "60"]
    } else {
        &["-b:v", "12000k", "-g", "60"]
    };
    let cases: [(&str, &[&str]); 6] = [
        ("default", &[]),
        ("g30", &["-g", "30"]),
        ("b4M", &["-b:v", "4M"]),
        ("b4M_g30", &["-b:v", "4M", "-g", "30"]),
        ("quality95", quality),
        ("u_vbr_12M_g60", vbr),
    ];
    let mut encoded = Vec::new();
    let mut inexact = Vec::new();
    for (name, options) in cases {
        let clip = format!("{name}.mp4");
        let mut args = vec![
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=8",
            "-filter_complex",
            &graph,
            "-map",
            "[v]",
            "-map",
            "0:a",
            "-c:v",
            H264,
        ];
        args.extend_from_slice(options);
        args.extend_from_slice(&["-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest", &clip]);
        let result = run(&build.ffmpeg, &build.out, &args);
        if result.code != Some(0) {
            eprintln!("{name}: encode failed: {}", tail(result.stderr.trim()));
            continue;
        }
        encoded.push(name);
        for n in [37_u32, 90, 95, 151, 203] {
            let time = format!("{:.6}", f64::from(n) / f64::from(FPS));
            let input = frames_off(&build, &["-ss", &time, "-i", &clip], "", n);
            let output = frames_off(&build, &["-i", &clip, "-ss", &time], "", n);
            let exact = frames_off(&build, &["-i", &clip], &format!("select=eq(n\\,{n}),"), n);
            eprintln!("{name}: n={n} in {input:.1?} out {output:.1?} exact {exact:.1?}");
            if !exact.is_some_and(|off| off.abs() < 0.5) {
                inexact.push((name, n, exact));
            }
        }
    }
    assert!(encoded.contains(&"default"), "the default encode failed");
    assert!(
        inexact.is_empty(),
        "frame-number picks were off: {inexact:?}"
    );
}

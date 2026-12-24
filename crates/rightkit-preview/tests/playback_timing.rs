//! Playback timing qualification on a real 1080p project: playing it for 20 s of wall time
//! while polling like a display loop records a median presentation lag under 1 frame, a p95
//! under 2 frames and a resident-memory growth under 450,000 KiB, and the measured numbers are
//! printed (and written to `RIGHTKIT_PREVIEW_PERF_RESULTS_DIR` when that folder is named) so the run is
//! recorded (CutRight#109).
//!
//! Pending-QA: runs only on real data with rightkit-qa snapshot and restore (rightkit#1437).
//!
//! It drives the exact code path the Tauri playback commands drive (`open_project` builds the
//! `Session`; `control`, `status` and `due_frame` are the bodies of `playback_control`,
//! `playback_status` and `playback_frame`), the same as playback_e2e.rs. Lag is the clock's frame
//! (`status.frame`) minus the frame the player delivered, sampled after each `due_frame`.
//!
//! The lag budgets are wall-clock budgets: they are asserted only in a qualification run on an
//! idle host (`RIGHTKIT_PREVIEW_PERF_QUALIFY=1`, the switch playback_e2e.rs uses). Otherwise the test
//! prints `SKIP: ...` for them, still measures and prints every number, and still asserts what
//! does not depend on host load: real 1080p non-blank frames, monotone frame order, the memory
//! budget and that the playhead moved with the wall clock. A SKIP is reported as not run.
//!
//! Memory is the resident set of this process (`ps` on Unix, the working set through PowerShell
//! on Windows, the same helper as playback_e2e.rs); the ffmpeg decode children are other
//! processes and are not part of the figure. Needs the staged runtime (RIGHTKIT_FFMPEG and
//! RIGHTKIT_FFPROBE, or `RIGHTKIT_PREVIEW_RESOURCES`/runtime) and a GPU context for the
//! compositor.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use rightkit_compose::native::OutputSpec;
use rightkit_preview::{open_project, Session};
use rightkit_timeline::{Action, Fps, Ticks, VideoClip, TICKS_PER_SECOND};
use rightkit_video_project::source::add_source;
use rightkit_video_project::{Access, MediaTools, Project};
use serde_json::json;

/// The host's own H.264 encoder: the bundled LGPL ffmpeg has no libx264 (a copy of the constant
/// in playback_e2e.rs).
const H264: &str = if cfg!(target_os = "macos") {
    "h264_videotoolbox"
} else {
    "h264_mf"
};

/// Wall time the project is played for.
const PLAY: Duration = Duration::from_secs(20);
/// Budgets from the issue.
const MEDIAN_LAG_BELOW: i64 = 1;
const P95_LAG_BELOW: i64 = 2;
const RSS_GROWTH_BELOW_KIB: u64 = 450_000;
/// One delivered 1080p RGBA frame: the 24-byte header plus the pixels.
const PAYLOAD_BYTES: usize = 24 + 1920 * 1080 * 4;

fn resource_dir() -> PathBuf {
    std::env::var_os("RIGHTKIT_PREVIEW_RESOURCES")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))
}

/// The staged ffmpeg and ffprobe (a copy of the lookup in playback_e2e.rs).
fn tools() -> Option<(PathBuf, PathBuf)> {
    let from_env = |var: &str| std::env::var_os(var).map(PathBuf::from);
    let staged = resource_dir().join("runtime");
    let exe = |name: &str| staged.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let ffmpeg = from_env("RIGHTKIT_FFMPEG").unwrap_or_else(|| exe("ffmpeg"));
    let ffprobe = from_env("RIGHTKIT_FFPROBE").unwrap_or_else(|| exe("ffprobe"));
    (ffmpeg.is_file() && ffprobe.is_file()).then_some((ffmpeg, ffprobe))
}

/// Runs the ffmpeg with `args` (a copy of the helper in playback_e2e.rs).
fn run(cmd: &Path, args: &[String]) {
    let out = Command::new(cmd)
        .args(["-v", "error"])
        .args(args)
        .output()
        .expect("spawn");
    assert!(
        out.status.success(),
        "{cmd:?} {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A 1920x1080@30 `src` video plus a sine tone, `secs` long (a copy of `make_clip_sized` in
/// playback_e2e.rs at the one size this test needs).
fn make_clip(ffmpeg: &Path, path: &Path, secs: i64, src: &str, tone: u32) {
    run(
        ffmpeg,
        &[
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!("{src}=size=1920x1080:rate=30:duration={secs}"),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!("sine=frequency={tone}:sample_rate=48000:duration={secs}"),
            "-c:v".into(),
            H264.into(),
            "-b:v".into(),
            "4M".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-c:a".into(),
            "aac".into(),
            "-shortest".into(),
            "-y".into(),
            path.display().to_string(),
        ],
    );
    assert!(path.is_file());
}

/// Resident memory of this process in KiB (`ps` on Unix, the working set on Windows; a copy of
/// the helper in playback_e2e.rs). 0 means the figure could not be read.
fn rss_kb() -> u64 {
    let pid = std::process::id().to_string();
    let out = if cfg!(windows) {
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                &format!("[int64]((Get-Process -Id {pid}).WorkingSet64 / 1024)"),
            ])
            .output()
            .unwrap()
    } else {
        Command::new("ps")
            .args(["-o", "rss=", "-p", &pid])
            .output()
            .unwrap()
    };
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .unwrap_or(0)
}

/// The clock's current frame.
fn clock_frame(session: &Session) -> i64 {
    session.status(Instant::now())["frame"].as_i64().unwrap()
}

/// The frame index a `due_frame` payload names (`[u32 w][u32 h][u32 frame][u32 total][f64 pts]`).
fn delivered_frame(payload: &[u8]) -> i64 {
    i64::from(u32::from_le_bytes(payload[8..12].try_into().unwrap()))
}

/// One display-loop poll.
struct Sample {
    /// The frame the player delivered.
    frame: i64,
    /// The clock's frame after the delivery minus the delivered frame.
    lag: i64,
    /// Whether every sampled pixel byte of the picture is zero.
    blank: bool,
}

/// Polls the session like a display loop for `wall`, checking each payload is a real 1080p frame.
fn collect(session: &mut Session, wall: Duration) -> Vec<Sample> {
    let t0 = Instant::now();
    let mut out = Vec::new();
    while t0.elapsed() < wall {
        let payload = session.due_frame().expect("due_frame");
        assert_eq!(
            payload.len(),
            PAYLOAD_BYTES,
            "a delivered frame is not a 1920x1080 RGBA payload"
        );
        let frame = delivered_frame(&payload);
        let lag = clock_frame(session) - frame;
        let blank = payload[24..]
            .as_chunks::<4>()
            .0
            .iter()
            .step_by(249)
            .all(|px| px[..3].iter().all(|b| *b == 0));
        out.push(Sample { frame, lag, blank });
        thread::sleep(Duration::from_millis(7));
    }
    out
}

fn percentile(sorted: &[i64], pct: usize) -> i64 {
    sorted[(sorted.len() * pct / 100).min(sorted.len() - 1)]
}

#[test]
#[ignore = "needs a staged editing runtime (RIGHTKIT_PREVIEW_RESOURCES) and a GPU"]
fn sustained_1080p_playback_meets_the_lag_and_memory_budgets() {
    let Some((ffmpeg, _)) = tools() else {
        eprintln!("SKIP: staged ffmpeg/ffprobe not found");
        panic!("playback_timing not run: staged ffmpeg/ffprobe not found");
    };
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("timing-a.mp4");
    let b = tmp.path().join("timing-b.mp4");
    make_clip(&ffmpeg, &a, 12, "testsrc2", 440);
    make_clip(&ffmpeg, &b, 12, "smptehdbars", 880);

    // A real two-source 1080p edit: eight 3 s clips alternating the sources, a cut every 3 s,
    // 24 s = 720 frames, so the 20 s of play crosses six cuts.
    let dir = tmp.path().join("timing");
    let media = MediaTools::resolve(Some(&resource_dir())).unwrap();
    Project::init(&dir, Some("timing"), Fps::new(30, 1).unwrap()).unwrap();
    let mut p = Project::open(&dir, Access::Write).unwrap();
    let ra = add_source(&mut p, &media, &a, true, false).unwrap();
    let rb = add_source(&mut p, &media, &b, true, false).unwrap();
    let clips = [
        ("t1", &ra.id, 0i64, 3i64),
        ("t2", &rb.id, 0, 3),
        ("t3", &ra.id, 3, 6),
        ("t4", &rb.id, 3, 6),
        ("t5", &ra.id, 6, 9),
        ("t6", &rb.id, 6, 9),
        ("t7", &ra.id, 9, 12),
        ("t8", &rb.id, 9, 12),
    ];
    for (index, (id, source, from, to)) in clips.iter().enumerate() {
        p.edit(Action::InsertClip {
            track_id: "V1".into(),
            index,
            clip: VideoClip {
                id: (*id).into(),
                source: (*source).clone(),
                source_in: Ticks(from * TICKS_PER_SECOND),
                source_out: Ticks(to * TICKS_PER_SECOND),
            },
        })
        .unwrap();
    }
    drop(p);

    let mut session = match open_project(&dir, &media, None, OutputSpec::full(1920, 1080)) {
        Ok(session) => session,
        Err(e) => {
            // A host with no GPU adapter cannot create the offscreen compositor; every other
            // failure is a real failure.
            let message = e.message.to_lowercase();
            if e.code == "internal"
                && [
                    "adapter", "gpu", "wgpu", "vulkan", "metal", "dx12", "device",
                ]
                .iter()
                .any(|word| message.contains(word))
            {
                eprintln!("SKIP: no GPU context for the compositor: {}", e.message);
                panic!("playback_timing not run: no GPU context ({})", e.message);
            }
            panic!("open_project failed: {} ({})", e.message, e.code);
        }
    };
    let opened = session.status(Instant::now());
    assert_eq!(opened["total_frames"].as_i64(), Some(720), "{opened}");
    assert_eq!(
        (opened["width"].as_u64(), opened["height"].as_u64()),
        (Some(1920), Some(1080)),
        "{opened}"
    );

    // Rewind and let the prefetch settle, as the sustained test in playback_e2e.rs does, then
    // take the memory baseline.
    session.control("seek", 0.0, 0.0).unwrap();
    thread::sleep(Duration::from_millis(400));
    let rss_before = rss_kb();
    assert!(
        rss_before > 0,
        "could not read this process's resident memory"
    );
    let spawns_before = session.ffmpeg_spawns();

    session.control("play", 0.0, 0.0).unwrap();
    let samples = collect(&mut session, PLAY);
    session.control("pause", 0.0, 0.0).unwrap();
    let rss_after = rss_kb();
    assert!(
        rss_after > 0,
        "could not read this process's resident memory"
    );
    let spawns = session.ffmpeg_spawns() - spawns_before;
    let position_ms = session.status(Instant::now())["position_ms"]
        .as_f64()
        .unwrap();

    // The measurements.
    assert!(!samples.is_empty(), "the display loop sampled nothing");
    let frames: Vec<i64> = samples.iter().map(|s| s.frame).collect();
    let mut distinct = frames.clone();
    distinct.dedup();
    let blank = samples.iter().filter(|s| s.blank).count();
    let mut lags: Vec<i64> = samples.iter().map(|s| s.lag).collect();
    lags.sort_unstable();
    let median = lags[lags.len() / 2];
    let p95 = percentile(&lags, 95);
    let max_lag = *lags.last().unwrap();
    let grew_kb = rss_after.saturating_sub(rss_before);

    // The record of the run.
    let qualify = std::env::var("RIGHTKIT_PREVIEW_PERF_QUALIFY").as_deref() == Ok("1");
    let result = json!({
        "issue": "bogusyogi/CutRight#109",
        "os": std::env::consts::OS,
        "qualification_run": qualify,
        "project": "1920x1080@30, 8 clips of 3 s over 2 sources, 720 frames",
        "play_seconds": PLAY.as_secs(),
        "samples": samples.len(),
        "distinct_frames": distinct.len(),
        "blank_frames": blank,
        "lag_frames": {"median": median, "p95": p95, "max": max_lag},
        "lag_budget_frames": {"median_below": MEDIAN_LAG_BELOW, "p95_below": P95_LAG_BELOW},
        "rss_kib": {"before": rss_before, "after": rss_after, "growth": grew_kb},
        "rss_growth_budget_kib": RSS_GROWTH_BELOW_KIB,
        "ffmpeg_spawns_during_play": spawns,
        "final_position_ms": position_ms,
    });
    eprintln!("PLAYBACK TIMING RESULT: {result}");
    if let Some(folder) = std::env::var_os("RIGHTKIT_PREVIEW_PERF_RESULTS_DIR") {
        let folder = PathBuf::from(folder);
        std::fs::create_dir_all(&folder).expect("create the results folder");
        std::fs::write(
            folder.join("playback-timing.json"),
            serde_json::to_string_pretty(&result).unwrap(),
        )
        .expect("write the results file");
    }

    // Asserted on every host: what does not depend on host load.
    assert_eq!(blank, 0, "{blank} delivered frames were entirely black");
    assert!(
        frames.windows(2).all(|w| w[0] <= w[1]),
        "presented frames went backwards"
    );
    assert!(
        distinct.len() >= 2,
        "playback presented no new frame in {} s",
        PLAY.as_secs()
    );
    assert!(
        position_ms >= 19_000.0,
        "the playhead reached {position_ms} ms after {} s of play",
        PLAY.as_secs()
    );
    assert!(
        grew_kb < RSS_GROWTH_BELOW_KIB,
        "playback grew resident memory by {grew_kb} KiB (budget {RSS_GROWTH_BELOW_KIB} KiB)"
    );

    // Asserted in a qualification run on an idle host: the wall-clock budgets.
    if qualify {
        assert!(
            median < MEDIAN_LAG_BELOW,
            "median presentation lag {median} frames (budget under {MEDIAN_LAG_BELOW})"
        );
        assert!(
            p95 < P95_LAG_BELOW,
            "p95 presentation lag {p95} frames (budget under {P95_LAG_BELOW})"
        );
        // 30 fps for 20 s is 600 frames; a player that keeps up presents nearly all of them.
        assert!(
            distinct.len() >= 558,
            "{} distinct frames in {} s of play: the player is not keeping up",
            distinct.len(),
            PLAY.as_secs()
        );
    } else {
        eprintln!(
            "SKIP: the median/p95 lag budgets need RIGHTKIT_PREVIEW_PERF_QUALIFY=1 on an idle host; \
             the numbers above are measured but not asserted (reported as not run)"
        );
    }
}

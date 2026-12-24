use std::path::PathBuf;

use rightkit_mpv::{find_mpv, Control, Mpv, MpvConfig, MpvError, PlayerState, Source, Status};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

/// Compiled, never run: driving a player needs a real mpv.
fn drive(mpv: Mpv, source: &Source) -> Result<(), MpvError> {
    mpv.load(source, Some(1.0))?;
    mpv.control(Control::TogglePause)?;
    mpv.control(Control::SubtitleTrack(None))?;
    let _ = (mpv.state(), mpv.is_alive(), mpv.pid());
    mpv.stop();
    Ok(())
}

fn config(binary: PathBuf, flags: &[&str]) -> MpvConfig {
    MpvConfig {
        binary,
        wid: None,
        title: "registry consumer".to_owned(),
        extra_safe_flags: flags.iter().map(|f| (*f).to_owned()).collect(),
    }
}

fn main() {
    let _: fn(Mpv, &Source) -> Result<(), MpvError> = drive;
    let idle = PlayerState::default();
    check(
        "a new player state is idle",
        idle.status == Status::Idle && idle.session == 0 && idle.error.is_none(),
    );

    // Stands in for the mpv binary: it only has to exist. It is never started.
    let stand_in = std::env::temp_dir().join(format!("rk-mpv-consumer-{}", std::process::id()));
    std::fs::write(&stand_in, b"not mpv").expect("write stand-in");
    check(
        "a relative candidate is skipped",
        find_mpv(
            &[PathBuf::from("relative/mpv"), stand_in.clone()],
            None,
            None,
        ) == Some(stand_in.clone()),
    );
    check(
        "a relative binary is not launched",
        matches!(
            Mpv::start(config(PathBuf::from("mpv"), &[]), |_: PlayerState| {}),
            Err(MpvError::Launch(_))
        ),
    );
    check(
        "a flag that loads code is refused",
        matches!(
            Mpv::start(
                config(stand_in.clone(), &["--script=x.lua"]),
                |_: PlayerState| {}
            ),
            Err(MpvError::Refused(_))
        ),
    );

    #[cfg(windows)]
    {
        use rightkit_mpv::surface;
        use std::io::ErrorKind::InvalidInput;
        check(
            "null window handles are refused",
            matches!(surface::create_child(0), Err(e) if e.kind() == InvalidInput)
                && matches!(surface::place(0, 0, 0, 1, 1), Err(e) if e.kind() == InvalidInput)
                && matches!(surface::destroy(0), Err(e) if e.kind() == InvalidInput),
        );
    }

    if let Err(e) = std::fs::remove_file(&stand_in) {
        eprintln!("temp file left behind: {e}");
    }
    println!("OK rightkit-mpv 0.1.0 (registry consumer, public API, no player started)");
}

// 26b: a real system drop (rightkit_qa::os_drop, the function OwnerApp::drop_files and drop_text call)
// onto a drop target that is another process.
//
// Linux: the target is a child of this executable (xtarget.rs), a small X11 client of its own with its own
// window and pid. The drag source is the crate's: XTest moves the real pointer onto the child's window and
// XDND 5 runs between the two processes. What the scenarios compare is two independent records of the same
// drop: the crate's DropReport (which window and pid the drop reached, what the target answered) and the
// child's own events.log, plus the bytes the child wrote down when the data reached it.
// A target that does not take the drop has three different outcomes, one scenario each: a window that is not
// XDND-aware gets no report (drop_on returns an error and offers nothing); an aware target that answers with the
// accept bit clear gets a report with status_received true and accepted false; an aware target that never
// answers XdndStatus gets a report with status_received false and accepted false. A report with accepted true
// and status_received false does not occur: os_drop sets both from the one XdndStatus (os_drop.rs:557-558 in
// rightkit-qa 0.10.26), so no scenario builds one or asserts on one.
// Windows and macOS: os_drop::drop_on must refuse in words and drag nothing.
use crate::report::Report;

#[cfg(target_os = "linux")]
pub fn run(report: &mut Report) {
    linux::run(report)
}

#[cfg(not(target_os = "linux"))]
pub fn run(report: &mut Report) {
    use rightkit_qa::os_drop::{drop_on, DragPayload, DropPoint};
    report.scenario("26b-drop-unsupported", || {
        let at = DropPoint {
            page_x: 1.0,
            page_y: 1.0,
            viewport_w: 2.0,
            viewport_h: 2.0,
            app_pid: std::process::id(),
        };
        let os = std::env::consts::OS;
        for (what, payload) in [
            ("files", DragPayload::Files(Vec::new())),
            ("text", DragPayload::Text("text".into())),
        ] {
            let refusal = match drop_on("", &payload, at) {
                Ok(done) => return Err(format!("a {what} drop answered on {os}: {done:?}")),
                Err(e) => e.0,
            };
            let said = ["not built yet", "nothing was dragged", os];
            if let Some(missing) = said.iter().find(|part| !refusal.contains(**part)) {
                return Err(format!(
                    "the {what} refusal on {os} lacks {missing:?}: {refusal}"
                ));
            }
        }
        Ok(())
    });
}

#[cfg(target_os = "linux")]
mod linux {
    use super::Report;
    use crate::report::{ensure, expect_eq, TempDir};
    use crate::xtarget::{FLAG, WIN_H, WIN_W};
    use rightkit_qa::os_drop::{
        drop_on, fixture_names, uri_list, DragPayload, DropPoint, DropReport,
    };
    use std::fs::{self, File};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    const NOT_COVERED_NO_DISPLAY: &str = "NOT COVERED: no X display (DISPLAY is unset). The 26b drop scenarios need an X server; the Linux gate host provides one, for example `xvfb-run -a -s \"-screen 0 1280x1024x24\" <the consumer binary>`";

    pub fn run(report: &mut Report) {
        let display = display();
        report.scenario("26b-fixture-rule", fixture_rule);
        report.scenario("26b-drop-files", || drop_files(&shown(&display)?));
        report.scenario("26b-drop-text", || drop_text(&shown(&display)?));
        report.scenario("26b-drop-not-aware", || drop_not_aware(&shown(&display)?));
        report.scenario("26b-drop-refused-by-target", || {
            drop_refused(&shown(&display)?)
        });
        report.scenario("26b-drop-status-withheld", || {
            drop_status_withheld(&shown(&display)?)
        });
    }

    fn display() -> Result<String, String> {
        let display = std::env::var("DISPLAY").unwrap_or_default();
        if display.trim().is_empty() {
            return Err(NOT_COVERED_NO_DISPLAY.to_string());
        }
        match x11rb::connect(Some(display.as_str())) {
            Ok(_) => Ok(display),
            Err(e) => Err(format!(
                "NOT COVERED: the X display {display} refused a connection: {e}"
            )),
        }
    }

    fn shown(display: &Result<String, String>) -> Result<String, String> {
        display.clone()
    }

    /// One line of the target's events.log: `kind key=value ...`.
    struct Line {
        kind: String,
        fields: Vec<(String, String)>,
    }

    impl Line {
        fn number(&self, key: &str) -> Result<u32, String> {
            self.fields
                .iter()
                .find(|(k, _)| k == key)
                .and_then(|(_, v)| v.parse().ok())
                .ok_or_else(|| format!("the target's `{}` line has no number {key}", self.kind))
        }
    }

    struct Events(Vec<Line>);

    impl Events {
        fn parse(text: &str) -> Events {
            let lines = text
                .lines()
                .filter_map(|line| {
                    let mut words = line.split_whitespace();
                    let kind = words.next()?.to_string();
                    let fields = words
                        .filter_map(|w| w.split_once('='))
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect();
                    Some(Line { kind, fields })
                })
                .collect();
            Events(lines)
        }

        fn of(&self, kind: &str) -> Vec<&Line> {
            self.0.iter().filter(|l| l.kind == kind).collect()
        }
    }

    /// The child process that is the drop target.
    struct Target {
        child: Child,
        dir: PathBuf,
        pid: u32,
        window: u32,
    }

    impl Target {
        fn start(mode: &str, dir: &Path) -> Result<Target, String> {
            fs::create_dir_all(dir).map_err(|e| format!("create the target folder: {e}"))?;
            let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
            let stderr = File::create(dir.join("stderr.txt"))
                .map_err(|e| format!("create stderr.txt: {e}"))?;
            let mut child = Command::new(exe)
                .arg(FLAG)
                .arg(mode)
                .arg(dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::from(stderr))
                .spawn()
                .map_err(|e| format!("start the {mode} target: {e}"))?;
            let until = Instant::now() + Duration::from_secs(20);
            loop {
                if let Ok(text) = fs::read_to_string(dir.join("ready")) {
                    return match parse_ready(&text) {
                        Some((pid, window)) if pid == child.id() => Ok(Target {
                            child,
                            dir: dir.to_path_buf(),
                            pid,
                            window,
                        }),
                        _ => {
                            let _ = child.kill();
                            let _ = child.wait();
                            Err(format!("the {mode} target's ready file is wrong: {text:?}"))
                        }
                    };
                }
                let gone = child.try_wait().ok().flatten();
                if gone.is_some() || Instant::now() >= until {
                    let _ = child.kill();
                    let _ = child.wait();
                    let said = fs::read_to_string(dir.join("stderr.txt")).unwrap_or_default();
                    return Err(format!(
                        "the {mode} target never became ready (exited: {gone:?}): {}",
                        said.trim()
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }

        /// The drop point: the middle of the target's window.
        fn point(&self) -> DropPoint {
            DropPoint {
                page_x: f64::from(WIN_W) / 2.0,
                page_y: f64::from(WIN_H) / 2.0,
                viewport_w: f64::from(WIN_W),
                viewport_h: f64::from(WIN_H),
                app_pid: self.pid,
            }
        }

        fn events(&self) -> Events {
            let text = fs::read_to_string(self.dir.join("events.log")).unwrap_or_default();
            Events::parse(&text)
        }

        /// The events once `done` holds for them, or whatever the target had written after two seconds.
        fn events_until(&self, done: impl Fn(&Events) -> bool) -> Events {
            let until = Instant::now() + Duration::from_secs(2);
            loop {
                let events = self.events();
                if done(&events) || Instant::now() >= until {
                    return events;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        fn file(&self, name: &str) -> Option<Vec<u8>> {
            fs::read(self.dir.join(name)).ok()
        }
    }

    impl Drop for Target {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn parse_ready(text: &str) -> Option<(u32, u32)> {
        let mut pid = None;
        let mut window = None;
        for word in text.split_whitespace() {
            match word.split_once('=') {
                Some(("pid", v)) => pid = v.parse().ok(),
                Some(("window", v)) => window = v.parse().ok(),
                _ => {}
            }
        }
        Some((pid?, window?))
    }

    /// What the crate says about where the drop went, against what the target says it received. The
    /// crate's report is a record by the drag source; events.log is a record by the other process.
    /// They agree only when the drop reached the child's own window.
    fn attribution(report: &DropReport, target: &Target, events: &Events) -> Result<(), String> {
        let harness = std::process::id();
        ensure(target.pid != harness && target.pid != 0, || {
            format!("the target pid {} is not a separate process", target.pid)
        })?;
        ensure(target.window != 0, || {
            "the target has no window".to_string()
        })?;
        expect_eq("the report's protocol", report.protocol.as_str(), "xdnd")?;
        expect_eq("the XDND version", report.version, 5)?;
        expect_eq(
            "the report's target pid",
            report.target_pid,
            Some(target.pid),
        )?;
        expect_eq(
            "the report's target window",
            report.target_window,
            target.window,
        )?;
        ensure(report.target_is_app, || {
            "the report does not take the target for the app's own window".to_string()
        })?;
        ensure(report.system_answered(), || {
            "the report has no XdndStatus, so no system answer".to_string()
        })?;
        let enters = events.of("enter");
        expect_eq("XdndEnter messages the target received", enters.len(), 1)?;
        let source = enters[0].number("source")?;
        ensure(source != 0 && source != target.window, || {
            format!("the drag source window {source} is not another window")
        })?;
        expect_eq(
            "XDND version the target saw",
            enters[0].number("version")?,
            5,
        )?;
        let positions = events.of("position");
        ensure(report.positions_sent >= 1, || {
            "the crate sent no XdndPosition".to_string()
        })?;
        expect_eq(
            "XdndPosition messages the target received",
            positions.len(),
            report.positions_sent as usize,
        )?;
        for position in &positions {
            expect_eq("a position's source", position.number("source")?, source)?;
        }
        let statuses = events.of("status");
        expect_eq(
            "XdndStatus messages the target sent",
            statuses.len(),
            positions.len(),
        )?;
        for status in &statuses {
            expect_eq(
                "an XdndStatus's sender",
                status.number("from")?,
                target.window,
            )?;
            expect_eq("an XdndStatus's addressee", status.number("to")?, source)?;
        }
        Ok(())
    }

    /// The drop was accepted and finished: both sides say so, and the Finished came from the target.
    fn finished_by_target(
        report: &DropReport,
        target: &Target,
        events: &Events,
    ) -> Result<(), String> {
        ensure(report.completed(), || {
            format!("the crate did not record a completed drop: {report:?}")
        })?;
        expect_eq(
            "the last XdndStatus action",
            report.action.as_deref(),
            Some("XdndActionCopy"),
        )?;
        expect_eq(
            "the XdndFinished action",
            report.finished_action.as_deref(),
            Some("XdndActionCopy"),
        )?;
        let source = events.of("enter")[0].number("source")?;
        let finished = events.of("finished");
        expect_eq("XdndFinished messages the target sent", finished.len(), 1)?;
        expect_eq(
            "the XdndFinished sender",
            finished[0].number("from")?,
            target.window,
        )?;
        expect_eq(
            "the XdndFinished addressee",
            finished[0].number("to")?,
            source,
        )?;
        expect_eq(
            "the XdndFinished success bit",
            finished[0].number("success")?,
            1,
        )?;
        expect_eq(
            "XdndDrop messages the target received",
            events.of("drop").len(),
            1,
        )
    }

    fn drop_files(display: &str) -> Result<(), String> {
        let tmp = TempDir::new("rk-qa-xdnd-files")?;
        let fixtures = tmp.path().join("fixtures");
        fs::create_dir_all(&fixtures).map_err(|e| format!("create the fixtures: {e}"))?;
        let first = fixtures.join("alpha.txt");
        let second = fixtures.join("second file.txt");
        let third = fixtures.join("tag#3.txt");
        let first_bytes: &[u8] = b"alpha fixture bytes\n";
        let second_bytes: &[u8] = b"second fixture\r\nwith two lines\n";
        let third_bytes: &[u8] = b"third fixture, a name with a number sign\n";
        fs::write(&first, first_bytes).map_err(|e| format!("write a fixture: {e}"))?;
        fs::write(&second, second_bytes).map_err(|e| format!("write a fixture: {e}"))?;
        fs::write(&third, third_bytes).map_err(|e| format!("write a fixture: {e}"))?;
        let root = fixtures
            .to_str()
            .filter(|r| {
                r.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/-._~".contains(&b))
            })
            .ok_or_else(|| format!("the fixture folder {fixtures:?} needs URI escapes"))?;
        let want = format!(
            "file://{root}/alpha.txt\r\nfile://{root}/second%20file.txt\r\nfile://{root}/tag%233.txt\r\n"
        );
        let paths = vec![first, second, third];
        ensure(uri_list(&paths) == want.as_bytes(), || {
            "os_drop::uri_list does not write file:// lines ended by CRLF with %20 for a space and %23 for a number sign"
                .to_string()
        })?;

        let target = Target::start("aware", &tmp.path().join("target"))?;
        let done = drop_on(display, &DragPayload::Files(paths), target.point())
            .map_err(|e| format!("drop_on refused the drop: {}", e.0))?;
        let events = target.events();
        attribution(&done, &target, &events)?;
        finished_by_target(&done, &target, &events)?;
        expect_eq(
            "the offered types",
            done.offered.clone(),
            vec!["text/uri-list".to_string()],
        )?;
        expect_eq(
            "the files the report names",
            done.files.clone(),
            vec![
                "alpha.txt".to_string(),
                "second file.txt".to_string(),
                "tag#3.txt".to_string(),
            ],
        )?;
        expect_eq(
            "the types the target read",
            done.data_requested.clone(),
            vec!["text/uri-list".to_string()],
        )?;
        let received = target
            .file("received.bin")
            .ok_or("the target wrote nothing down")?;
        // The bytes the child received, not the crate's own encoding: the number sign arrived as %23, and no
        // raw one is anywhere in the list (the fixture folder holds none, checked above).
        let escaped: &[u8] = b"/tag%233.txt\r\n";
        ensure(
            received.windows(escaped.len()).any(|part| part == escaped),
            || {
                format!(
                    "the target did not receive tag%233.txt for the file tag#3.txt: {:?}",
                    String::from_utf8_lossy(&received)
                )
            },
        )?;
        ensure(!received.contains(&b'#'), || {
            format!(
                "the target received a raw number sign: {:?}",
                String::from_utf8_lossy(&received)
            )
        })?;
        ensure(received == want.as_bytes(), || {
            format!(
                "the target received {:?}, the drop offered {want:?}",
                String::from_utf8_lossy(&received)
            )
        })?;
        expect_eq(
            "the first dropped file as the target read it",
            target.file("dropped-0.bin"),
            Some(first_bytes.to_vec()),
        )?;
        expect_eq(
            "the second dropped file as the target read it",
            target.file("dropped-1.bin"),
            Some(second_bytes.to_vec()),
        )?;
        expect_eq(
            "the third dropped file, tag#3.txt, as the target read it from tag%233.txt",
            target.file("dropped-2.bin"),
            Some(third_bytes.to_vec()),
        )?;
        expect_eq("the target's own count", events.of("received").len(), 1)?;
        expect_eq(
            "the target's own byte count",
            events.of("received")[0].number("bytes")? as usize,
            want.len(),
        )
    }

    fn drop_text(display: &str) -> Result<(), String> {
        let tmp = TempDir::new("rk-qa-xdnd-text")?;
        let text = "text dropped by the registry consumer: caf\u{e9} \u{2713}\nline two";
        let target = Target::start("aware", &tmp.path().join("target"))?;
        let done = drop_on(
            display,
            &DragPayload::Text(text.to_string()),
            target.point(),
        )
        .map_err(|e| format!("drop_on refused the drop: {}", e.0))?;
        let events = target.events();
        attribution(&done, &target, &events)?;
        finished_by_target(&done, &target, &events)?;
        expect_eq(
            "the offered types",
            done.offered.clone(),
            vec!["text/plain".to_string(), "UTF8_STRING".to_string()],
        )?;
        ensure(done.files.is_empty(), || {
            format!("a text drop names files: {:?}", done.files)
        })?;
        expect_eq(
            "the types the target read",
            done.data_requested.clone(),
            vec!["UTF8_STRING".to_string()],
        )?;
        expect_eq(
            "the text the target received",
            target.file("received.bin"),
            Some(text.as_bytes().to_vec()),
        )?;
        expect_eq(
            "the type the target asked for",
            target.file("received.type"),
            Some(b"UTF8_STRING".to_vec()),
        )
    }

    fn drop_not_aware(display: &str) -> Result<(), String> {
        let tmp = TempDir::new("rk-qa-xdnd-unaware")?;
        let target = Target::start("unaware", &tmp.path().join("target"))?;
        let refusal = match drop_on(
            display,
            &DragPayload::Text("nobody asked for this".to_string()),
            target.point(),
        ) {
            Ok(done) => {
                return Err(format!(
                    "a window that is not XDND-aware answered: {done:?}"
                ));
            }
            Err(e) => e.0,
        };
        ensure(refusal.contains("no drop-aware window"), || {
            format!("the refusal does not say no drop-aware window was found: {refusal}")
        })?;
        ensure(!refusal.contains("no window of the app's process"), || {
            format!("the target's window was never found, so this proves nothing: {refusal}")
        })?;
        std::thread::sleep(Duration::from_millis(300));
        let seen = target.events().0.len();
        expect_eq("XDND messages the unaware window received", seen, 0)?;
        expect_eq(
            "what the unaware window received",
            target.file("received.bin"),
            None,
        )
    }

    fn drop_refused(display: &str) -> Result<(), String> {
        let tmp = TempDir::new("rk-qa-xdnd-refuse")?;
        let target = Target::start("refuse", &tmp.path().join("target"))?;
        let done = drop_on(
            display,
            &DragPayload::Text("offered and refused".to_string()),
            target.point(),
        )
        .map_err(|e| format!("drop_on: {}", e.0))?;
        let events = target.events_until(|e| !e.of("leave").is_empty());
        expect_eq("the report's target pid", done.target_pid, Some(target.pid))?;
        expect_eq(
            "the report's target window",
            done.target_window,
            target.window,
        )?;
        ensure(done.status_received && !done.accepted, || {
            format!("the target's refusal is not in the report: {done:?}")
        })?;
        ensure(
            !done.dropped && !done.finished && done.data_requested.is_empty(),
            || format!("a refused drop went on: {done:?}"),
        )?;
        ensure(!done.completed(), || {
            "a refused drop counts as completed".to_string()
        })?;
        let statuses = events.of("status");
        ensure(!statuses.is_empty(), || {
            "the target answered no XdndStatus".to_string()
        })?;
        for status in &statuses {
            expect_eq(
                "a refusing target's accept bit",
                status.number("accept")?,
                0,
            )?;
            expect_eq(
                "an XdndStatus's sender",
                status.number("from")?,
                target.window,
            )?;
        }
        expect_eq(
            "XdndDrop messages the refusing target received",
            events.of("drop").len(),
            0,
        )?;
        ensure(!events.of("leave").is_empty(), || {
            "the source never left a target that refused".to_string()
        })?;
        expect_eq(
            "what the refusing target received",
            target.file("received.bin"),
            None,
        )
    }

    /// A target that is XDND-aware and withholds XdndStatus: it receives XdndEnter and every XdndPosition and
    /// never answers. The source gets no system answer, so there is nothing to accept: it must not drop, the
    /// target must not finish, and no data may move. This is a different outcome from the two above. The window
    /// that is not XDND-aware is never offered the drop (drop_on returns an error). The target that refuses
    /// answers (status_received true, accepted false). This one answers nothing (status_received false,
    /// accepted false), and drop_on still returns its report.
    fn drop_status_withheld(display: &str) -> Result<(), String> {
        let tmp = TempDir::new("rk-qa-xdnd-withheld")?;
        let target = Target::start("withhold", &tmp.path().join("target"))?;
        let done = drop_on(
            display,
            &DragPayload::Text("offered to a target that never answers".to_string()),
            target.point(),
        )
        .map_err(|e| format!("drop_on: {}", e.0))?;
        let events = target.events_until(|e| !e.of("leave").is_empty());
        // The crate's record: the drop reached the child's own window, and nothing came back.
        expect_eq("the report's protocol", done.protocol.as_str(), "xdnd")?;
        expect_eq("the XDND version", done.version, 5)?;
        expect_eq("the report's target pid", done.target_pid, Some(target.pid))?;
        expect_eq(
            "the report's target window",
            done.target_window,
            target.window,
        )?;
        ensure(done.target_is_app, || {
            "the report does not take the target for the app's own window".to_string()
        })?;
        ensure(done.positions_sent >= 1, || {
            "the crate sent no XdndPosition, so the target was never offered the drop".to_string()
        })?;
        ensure(!done.status_received && !done.system_answered(), || {
            format!("a target that sent no XdndStatus has a system answer in the report: {done:?}")
        })?;
        expect_eq("the report's accept bit", done.accepted, false)?;
        expect_eq("the report's last action", done.action.clone(), None)?;
        ensure(!done.dropped, || {
            format!("the source dropped on a target that never answered: {done:?}")
        })?;
        ensure(
            !done.finished && done.finished_accepted.is_none() && done.finished_action.is_none(),
            || format!("a target that never answered finished a drop: {done:?}"),
        )?;
        ensure(done.data_requested.is_empty(), || {
            format!("data moved to a target that never answered: {done:?}")
        })?;
        ensure(!done.completed(), || {
            "a drop nobody answered counts as completed".to_string()
        })?;
        expect_eq(
            "the offered types",
            done.offered.clone(),
            vec!["text/plain".to_string(), "UTF8_STRING".to_string()],
        )?;
        // The child's own record: it was reached, and it sent and received nothing more.
        let enters = events.of("enter");
        expect_eq("XdndEnter messages the target received", enters.len(), 1)?;
        expect_eq(
            "XDND version the target saw",
            enters[0].number("version")?,
            5,
        )?;
        expect_eq(
            "XdndPosition messages the target received",
            events.of("position").len(),
            done.positions_sent as usize,
        )?;
        ensure(!events.of("leave").is_empty(), || {
            "the source never left a target that never answered".to_string()
        })?;
        std::thread::sleep(Duration::from_millis(300));
        let later = target.events();
        for kind in ["status", "drop", "finished", "received"] {
            expect_eq(
                &format!("`{kind}` lines in the target's own log"),
                later.of(kind).len(),
                0,
            )?;
        }
        expect_eq(
            "what the silent target received",
            target.file("received.bin"),
            None,
        )?;
        expect_eq(
            "the type the silent target asked for",
            target.file("received.type"),
            None,
        )?;
        println!(
            "NOTE 26b-drop-status-withheld: an XDND-aware target that never sends XdndStatus is reported with status_received=false and accepted=false, and no drop, completion or data follows. The report accepted=true with status_received=false does not occur: os_drop sets both from the one XdndStatus (os_drop.rs:557-558 in rightkit-qa 0.10.26), so none was built here."
        );
        Ok(())
    }

    /// The rule that a drop offers only a run's fixture files, checked where it names a refusal.
    fn fixture_rule() -> Result<(), String> {
        ensure(fixture_names(&[]).is_err(), || {
            "a file drop of no files was accepted".to_string()
        })?;
        let refusal = match fixture_names(&[PathBuf::from("/etc/hosts")]) {
            Ok(names) => {
                return Err(format!(
                    "a file outside the temp directory was accepted: {names:?}"
                ))
            }
            Err(e) => e.0,
        };
        ensure(
            refusal.contains("`hosts`") && !refusal.contains("/etc"),
            || format!("the refusal must name the file by name only: {refusal}"),
        )
    }
}

use super::*;

const NOWHERE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

struct Repo {
    temp: tempfile::TempDir,
}

impl Repo {
    /// One commit of `a.txt`, whose attributes name the driver `trap`; the file has been changed since.
    fn new() -> Self {
        let repo = Self {
            temp: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir(repo.folder()).unwrap();
        repo.git(&["init", "--quiet"]);
        repo.git(&["config", "core.autocrlf", "false"]);
        let attributes = "*.txt filter=trap diff=trap\n";
        std::fs::write(repo.folder().join(".gitattributes"), attributes).unwrap();
        repo.write("one\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "--quiet", "-m", "first"]);
        repo.write("changed\n");
        repo
    }

    fn folder(&self) -> PathBuf {
        self.temp.path().join("repo")
    }

    fn write(&self, text: &str) {
        std::fs::write(self.folder().join("a.txt"), text).unwrap();
    }

    fn marker(&self) -> PathBuf {
        self.temp.path().join("started")
    }

    /// A shell line that leaves the marker and then runs `then`.
    fn trap(&self, then: &str) -> String {
        let marker = self.marker().to_string_lossy().replace('\\', "/");
        format!("touch '{marker}'; {then}")
    }

    fn plain_git(&self, args: &[&str]) -> std::process::Output {
        crate::command_std("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", NOWHERE)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(self.folder())
            .output()
            .expect("git runs")
    }

    fn git(&self, args: &[&str]) -> String {
        let done = self.plain_git(args);
        let said = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "git {args:?}: {said}");
        String::from_utf8_lossy(&done.stdout).trim().to_owned()
    }

    fn read(&self, args: &[&str]) -> RunOutput {
        run_git_read(&self.folder(), args, &CaptureOptions::new()).unwrap()
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Each setting that names a program, and a read that starts it. The plain git comes first: a trap
/// that does not work proves nothing.
#[test]
fn no_setting_of_the_repository_starts_a_program() {
    type Setup = fn(&Repo) -> Vec<(&'static str, String)>;
    let cases: [(&[&str], Setup); 7] = [
        (&["status", "--porcelain"], |repo| {
            vec![("core.fsmonitor", repo.trap(":"))]
        }),
        (&["status", "--porcelain"], |repo| {
            // The same size as the committed text, so git has to compare the content.
            repo.write("two\n");
            vec![("filter.trap.clean", repo.trap("cat"))]
        }),
        (&["diff"], |repo| {
            vec![("filter.trap.process", repo.trap("exit 1"))]
        }),
        (&["diff"], |repo| vec![("diff.external", repo.trap(":"))]),
        (&["diff", "HEAD"], |repo| {
            vec![("diff.trap.command", repo.trap(":"))]
        }),
        (&["log", "-p"], |repo| {
            vec![("diff.trap.textconv", repo.trap("cat"))]
        }),
        (
            &["cat-file", "-e", "1111111111111111111111111111111111111111"],
            |repo| {
                vec![
                    ("core.repositoryFormatVersion", "1".into()),
                    ("extensions.partialClone", "origin".into()),
                    ("remote.origin.promisor", "true".into()),
                    ("protocol.ext.allow", "always".into()),
                    ("remote.origin.url", {
                        let marker = repo.marker().to_string_lossy().replace('\\', "/");
                        format!("ext::touch {marker}")
                    }),
                ]
            },
        ),
    ];
    for (args, setup) in cases {
        let repo = Repo::new();
        let settings = setup(&repo);
        for (name, value) in &settings {
            repo.git(&["config", name, value]);
        }
        repo.plain_git(args);
        assert!(repo.marker().exists(), "{settings:?} is no trap");
        std::fs::remove_file(repo.marker()).unwrap();

        let output = repo.read(args);
        assert!(!repo.marker().exists(), "git {args:?} with {settings:?}");
        if args[0] != "cat-file" {
            let said = text(&output.stderr.bytes);
            assert!(output.status.success(), "git {args:?}: {said}");
            assert!(!output.stdout.bytes.is_empty(), "git {args:?}");
        }
    }
}

/// What holds when the config changes during the run, after the settings were read.
#[test]
fn a_program_cannot_be_started_although_a_setting_names_one() {
    // SAFETY: geteuid has no preconditions.
    #[cfg(target_os = "linux")]
    if unsafe { libc::geteuid() } == 0 {
        return; // Linux does not hold root to the process limit.
    }
    let repo = Repo::new();
    let folder = plain(&repo.folder());
    let program = if cfg!(windows) {
        // No shell between: one free place in the job would be enough for it.
        "C:/Windows/System32/whoami.exe".to_owned()
    } else {
        repo.trap(":")
    };
    let (mut command, _job) = bound(&git_program(&folder).unwrap(), &folder).unwrap();
    command
        .command_mut()
        .arg("-c")
        .arg(format!("core.fsmonitor={program}"))
        .args(["status", "--porcelain"]);
    let output = run_command_capture(command, None, &CaptureOptions::new()).unwrap();
    let said = text(&output.stderr.bytes);
    assert!(output.status.success(), "{said}");
    assert!(text(&output.stdout.bytes).contains("a.txt"));
    assert!(!repo.marker().exists());
    if cfg!(windows) {
        assert!(said.contains("cannot spawn"), "{said}");
    }
}

#[test]
fn only_reading_commands_are_taken() {
    let repo = Repo::new();
    let refused: [&[&str]; 11] = [
        &["grep", "-nOtouch pwned", "x"],
        &["grep", "--open-files-in=touch pwned", "x"],
        &[],
        &["switch", "main"],
        &["-C", "elsewhere", "status"],
        &["config", "core.fsmonitor", "x"],
        &["worktree", "add", "x"],
        &["symbolic-ref", "HEAD", "refs/heads/x"],
        &["symbolic-ref", "-d", "HEAD"],
        &["diff", "--output=x"],
        &["log", "-p", "--output", "x"],
    ];
    for args in refused {
        let error = run_git_read(&repo.folder(), args, &CaptureOptions::new())
            .err()
            .unwrap_or_else(|| panic!("{args:?}"));
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{args:?}");
    }
    let head = repo.read(&["symbolic-ref", "--short", "HEAD"]);
    assert_eq!(
        text(&head.stdout.bytes).trim(),
        repo.git(&["symbolic-ref", "--short", "HEAD"])
    );
}

#[test]
fn a_commit_is_written_out_without_its_filters_and_without_a_trace_in_the_repository() {
    let repo = Repo::new();
    repo.git(&["config", "filter.trap.smudge", &repo.trap("cat")]);
    let into = repo.temp.path().join("into");
    std::fs::create_dir(&into).unwrap();
    let index = repo.temp.path().join("index");
    let output = export_tree(
        &repo.folder(),
        "HEAD",
        &into,
        &index,
        &CaptureOptions::new(),
    )
    .unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr.bytes));
    assert_eq!(
        std::fs::read_to_string(into.join("a.txt")).unwrap(),
        "one\n"
    );
    assert!(!repo.marker().exists());
    assert_eq!(repo.git(&["worktree", "list"]).lines().count(), 1);
    assert!(export_tree(
        &repo.folder(),
        "--force",
        &into,
        &index,
        &CaptureOptions::new()
    )
    .is_err());
}

#[test]
fn diff_leaves_the_index_of_the_repository_as_it_is() {
    let repo = Repo::new();
    // The committed content with another time stamp, which a plain `git diff` notes in the index.
    repo.write("one\n");
    let file = std::fs::File::options()
        .write(true)
        .open(repo.folder().join("a.txt"))
        .unwrap();
    file.set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
    let index = repo.folder().join(".git").join("index");
    let before = std::fs::read(&index).unwrap();
    let output = repo.read(&["diff", "--name-only"]);
    assert!(output.status.success(), "{}", text(&output.stderr.bytes));
    assert!(output.stdout.bytes.is_empty());
    assert_eq!(std::fs::read(&index).unwrap(), before);
}

#[test]
fn a_split_index_writes_nothing_into_the_repository() {
    let repo = Repo::new();
    repo.git(&["config", "core.splitIndex", "true"]);
    let into = repo.temp.path().join("into");
    std::fs::create_dir(&into).unwrap();
    let index = repo.temp.path().join("index");
    let output = export_tree(
        &repo.folder(),
        "HEAD",
        &into,
        &index,
        &CaptureOptions::new(),
    )
    .unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr.bytes));
    let shared = std::fs::read_dir(repo.folder().join(".git"))
        .unwrap()
        .filter(|entry| {
            let name = entry.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with("sharedindex.")
        })
        .count();
    assert_eq!(shared, 0);
}

#[test]
fn every_filter_is_turned_off_and_one_that_cannot_be_stops_the_read() {
    let names = b"core.bare\0filter.lfs.clean\0filter.a.b.process\0filter.lfs.smudge\0";
    let settings = filter_settings(names).unwrap();
    for filter in ["a.b", "lfs"] {
        for off in ["clean=", "smudge=", "process=", "required=false"] {
            assert!(settings.contains(&format!("filter.{filter}.{off}")));
        }
    }
    assert_eq!(settings.len(), 8);
    assert!(filter_settings(b"filter.a=b.clean\0").is_err());
    assert!(filter_settings(b"filter.\xff.clean\0").is_err());
}

#[test]
fn a_git_the_repository_brings_along_is_not_used() {
    let temp = tempfile::tempdir().unwrap();
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    let (repository, tools) = (temp.path().join("repo"), temp.path().join("tools"));
    for place in [&repository.join("sub"), &repository.join(".git"), &tools] {
        std::fs::create_dir_all(place).unwrap();
    }
    for place in [&repository, &tools] {
        std::fs::write(place.join(name), "").unwrap();
    }
    let path = std::env::join_paths([Path::new("."), &repository, &tools]).unwrap();
    assert_eq!(
        find_git(&repository.join("sub"), Some(&path)),
        Some(tools.join(name))
    );
}

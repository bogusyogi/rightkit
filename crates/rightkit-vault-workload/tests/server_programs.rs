//! Server programs under real operating system users: a real broker process, real unix sockets and the kernel's own peer
//! credentials. Run as root on Linux with `RK_WARDD_ROOT_TESTS=1`; without both, the test says so and does nothing,
//! because it creates (and removes) system users. Keys and secrets are made up.
#![cfg(all(target_os = "linux", feature = "broker"))]

use std::error::Error;
use std::io::Read;
use std::os::unix::fs::{chown, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rightkit_vault_sync::{ApproverSession, DeviceId, DeviceKeys, PairingRequest, PairingReveal};
use rightkit_vault_workload::broker::{
    apply_revocations, cli, fetch_key, protect_key, EnrollPrompts, Enrolled, Enrollment, Event,
    Report, Standing, StateDir, MACHINE_KEY_CREDENTIAL,
};
use rightkit_vault_workload::credential::{Body, KeySpec, ProgramSpec, ShareSpec};
use rightkit_vault_workload::package::{share_plaintext, Package, SealedShare, PACKAGE_FORMAT};
use rightkit_vault_workload::revocation::{Entry, List};
use rightkit_vault_workload::text::{hex_encode, random_id, sha256};
use rightkit_vault_workload::{seal, OFFER_FORMAT};
use serde_json::{json, Value};

type Outcome = Result<(), Box<dyn Error>>;

const HELPER: &str = "RK_WARDD_HELPER";
const PROGRAMS: [&str; 3] = ["shop", "mail", "jobs"];

fn value_of(program: &str, n: usize) -> String {
    format!("synthetic-{program}-key-{n}-value")
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ---- the helper process: the broker program, or a program asking for a key, under whatever user started it -------

fn broker_program(args: Vec<String>) -> ExitCode {
    let report: Report = Arc::new(|event: Event| println!("event {event:?}"));
    let enrolled = |_: &Enrolled| String::new();
    let status = |_: &Standing| String::new();
    let program = cli::Program {
        name: "wardd-test",
        service: "rk-wardd-test".to_string(),
        agent_app: "rk-wardd-test-agent".to_string(),
        version: "0.0.0".to_string(),
        report,
        prompts: EnrollPrompts {
            request: "",
            offer: "",
            reveal: "",
            code: "",
            compare: "",
            confirm: "",
            mismatch: "",
            refused: "",
            package: "",
        },
        enrolled: &enrolled,
        status: &status,
        revocations_kept: &|seq| format!("kept {seq}"),
        serving: &|_, _| "serving".to_string(),
    };
    cli::run(program, args.into_iter().map(Into::into))
}

/// Not a test of its own: what a spawned copy of this binary does.
#[test]
fn helper() {
    let Ok(text) = std::env::var(HELPER) else {
        return;
    };
    let args: Vec<String> = serde_json::from_str(&text).unwrap_or_default();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let code = match words.as_slice() {
        ["fetch", socket, token, key] => match fetch_key(Path::new(socket), token, key) {
            Ok(value) => {
                println!("VALUE:{}", String::from_utf8_lossy(&value));
                0
            }
            Err(e) => {
                println!("REFUSED:{e}");
                0
            }
        },
        ["read", path] => {
            match std::fs::read(path) {
                Ok(_) => println!("READ"),
                Err(e) => println!("UNREADABLE:{:?}", e.kind()),
            }
            0
        }
        ["connect", path] => {
            match UnixStream::connect(path) {
                Ok(_) => println!("CONNECTED"),
                Err(e) => println!("UNREACHABLE:{:?}", e.kind()),
            }
            0
        }
        _ => {
            let done = broker_program(args);
            u8::from(done != ExitCode::SUCCESS).into()
        }
    };
    std::process::exit(code);
}

fn helper_command(user: u32, words: &[&str]) -> Result<Command, Box<dyn Error>> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["--exact", "helper", "--nocapture", "--quiet"])
        .env(HELPER, serde_json::to_string(words)?)
        .uid(user)
        .gid(user);
    Ok(command)
}

/// The helper's answer line when run to its end as `user`.
fn ask(user: u32, words: &[&str]) -> Result<String, Box<dyn Error>> {
    let out = helper_command(user, words)?.output()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    [
        "VALUE:",
        "REFUSED:",
        "UNREADABLE:",
        "UNREACHABLE:",
        "READ",
        "CONNECTED",
    ]
    .iter()
    .find_map(|mark| text.find(mark))
    .map(|at| text[at..].lines().next().unwrap_or_default().to_string())
    .ok_or_else(|| format!("no answer: {text}{}", String::from_utf8_lossy(&out.stderr)).into())
}

// ---- the machine ------------------------------------------------------------------------------------------------

struct User(String, u32);

impl User {
    fn add(name: &str) -> Result<User, Box<dyn Error>> {
        let name = format!("rkw{name}{}", std::process::id() % 100_000);
        let added = Command::new("useradd")
            .args([
                "--system",
                "--no-create-home",
                "--user-group",
                "--shell",
                "/usr/sbin/nologin",
            ])
            .arg(&name)
            .status()?;
        if !added.success() {
            return Err(format!("useradd {name} failed").into());
        }
        let id = Command::new("id").args(["-u", &name]).output()?;
        let id = String::from_utf8_lossy(&id.stdout).trim().parse()?;
        Ok(User(name, id))
    }
}

impl Drop for User {
    fn drop(&mut self) {
        let _removed = Command::new("userdel").arg(&self.0).status();
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Scratch, Box<dyn Error>> {
        let dir = PathBuf::from("/run").join(random_id("rk-wardd-", 8)?);
        std::fs::create_dir(&dir)?;
        mode(&dir, 0o755)?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _removed = std::fs::remove_dir_all(&self.0);
    }
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _killed = self.0.kill();
        let _waited = self.0.wait();
    }
}

fn mode(path: &Path, bits: u32) -> std::io::Result<()> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits))
}

fn give(path: &Path, user: u32) -> std::io::Result<()> {
    chown(path, Some(user), Some(user))?;
    if path.is_dir() {
        for entry in std::fs::read_dir(path)? {
            give(&entry?.path(), user)?;
        }
    }
    Ok(())
}

/// Enrols `state` with a credential whose programs run as `users`, each with two keys of its own.
fn enrol(
    state: &Path,
    owner: &DeviceKeys,
    users: &[&str],
) -> Result<(StateDir, String), Box<dyn Error>> {
    let dir = StateDir::new(state.to_str().ok_or("path")?)?;
    let mut enrollment = Enrollment::start(&dir, "Test server")?;
    let message: Value = serde_json::from_str(enrollment.request())?;
    let request: PairingRequest = serde_json::from_value(message["request"].clone())?;
    let (mut approver, offer) = ApproverSession::begin(owner.id(), owner.id(), &request)?;
    let (reveal, code) =
        enrollment.receive_offer(&json!({ "format": OFFER_FORMAT, "offer": offer }).to_string())?;
    let reveal: Value = serde_json::from_str(&reveal)?;
    let reveal: PairingReveal = serde_json::from_value(reveal["reveal"].clone())?;
    let owner_code = approver.receive_reveal(&reveal)?;
    assert!(enrollment.confirm_code(&owner_code));
    approver.confirm_code(&code)?;

    let workload = DeviceId::derive(&request.sign_key, &request.enc_key);
    let id = random_id("wl_", 16)?;
    let (mut shares, mut sealed, mut programs) = (Vec::new(), Vec::new(), Vec::new());
    for (program, user) in PROGRAMS.iter().zip(users) {
        let mut keys = Vec::new();
        for n in 0..2 {
            let share = format!("sh_{program}_{n}");
            let aad = seal::share_aad(&id, &share, workload.as_str());
            let plain = share_plaintext("value", &value_of(program, n))?;
            let blob = seal::seal(&request.enc_key, &aad, &plain)?;
            shares.push(ShareSpec {
                id: share.clone(),
                sealed_sha256: hex_encode(&sha256(&blob)),
            });
            sealed.push(SealedShare {
                id: share.clone(),
                sealed: hex_encode(&blob),
            });
            keys.push(KeySpec {
                name: format!("{program}_key_{n}"),
                share,
            });
        }
        programs.push(ProgramSpec {
            name: (*program).to_string(),
            user: (*user).to_string(),
            unit: Some(format!("{program}.service")),
            keys,
        });
    }
    let body = Body {
        id: id.clone(),
        label: "Test server".to_string(),
        workload: workload.as_str().to_string(),
        workload_sign_key: hex_encode(&request.sign_key),
        workload_enc_key: hex_encode(request.enc_key.as_bytes()),
        issuer: owner.id().as_str().to_string(),
        issued_at: now() - 5,
        expires_at: now() + 3600,
        offline_grace_secs: 3600,
        principals: Vec::new(),
        programs,
        shares,
    };
    let package = Package {
        format: PACKAGE_FORMAT.to_string(),
        credential: body.to_signed(owner)?,
        issuer_sign_key: hex_encode(&owner.sign_public()),
        issuer_enc_key: hex_encode(owner.enc_public().as_bytes()),
        shares: sealed,
    };
    enrollment.finish(&dir, &dir.default_key_file(), &package.to_text()?, now())?;
    Ok((dir, id))
}

/// The broker as `user`, with systemd's part played by root: the credential socket is made here and passed as stdin.
fn start_broker(
    user: u32,
    state: &Path,
    key: &Path,
    tokens: &Path,
    creds: &UnixListener,
) -> Result<Child, Box<dyn Error>> {
    let text = |p: &Path| p.to_str().unwrap_or_default().to_string();
    let (state, key, tokens) = (text(state), text(key), text(tokens));
    let words = [
        "run",
        "--state-dir",
        &state,
        "--key-file",
        &key,
        "--programs-socket",
        &tokens,
        "--systemd-socket",
        "stdin",
    ];
    let stdin: std::os::fd::OwnedFd = creds.try_clone()?.into();
    Ok(helper_command(user, &words)?
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?)
}

/// The exit status and words of a broker that will not start.
fn refusal(mut child: Child) -> Result<(Option<i32>, String), Box<dyn Error>> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait()?.is_none() {
        if Instant::now() > deadline {
            child.kill()?;
            return Err("the broker started".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output()?;
    Ok((
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn wait_for(socket: &Path, child: &mut Child) -> Outcome {
    let deadline = Instant::now() + Duration::from_secs(20);
    while UnixStream::connect(socket).is_err() {
        if child.try_wait()?.is_some() || Instant::now() > deadline {
            let mut why = String::new();
            if let Some(mut err) = child.stderr.take() {
                child.kill()?;
                err.read_to_string(&mut why)?;
            }
            return Err(format!("the broker did not start: {why}").into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// What systemd does for `LoadCredential=`: bind an abstract name, connect, read to the end.
fn as_systemd(path: &Path, name: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    use rustix::net::{bind, connect, socket, AddressFamily, SocketAddrUnix, SocketType};
    let fd = socket(AddressFamily::UNIX, SocketType::STREAM, None)?;
    if !name.is_empty() {
        let unique = format!("{}{name}", random_id("", 8)?);
        bind(&fd, &SocketAddrUnix::new_abstract_name(unique.as_bytes())?)?;
    }
    connect(&fd, &SocketAddrUnix::new(path)?)?;
    let mut stream = UnixStream::from(fd);
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut value = Vec::new();
    stream.read_to_end(&mut value)?;
    Ok(value)
}

fn files_under(dir: &Path, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let kind = std::fs::symlink_metadata(&path)?.file_type();
        if kind.is_dir() {
            files_under(&path, found)?;
        } else if kind.is_file() {
            found.push(path);
        }
    }
    Ok(())
}

#[test]
fn three_programs_each_read_their_own_keys_and_nothing_else() -> Outcome {
    let root = rustix::process::geteuid().is_root();
    if !root || std::env::var_os("RK_WARDD_ROOT_TESTS").is_none() {
        eprintln!("not run: needs root and RK_WARDD_ROOT_TESTS=1 (creates system users)");
        return Ok(());
    }
    let broker = User::add("d")?;
    let users = [User::add("a")?, User::add("b")?, User::add("c")?];
    let names: Vec<&str> = users.iter().map(|u| u.0.as_str()).collect();

    let scratch = Scratch::new()?;
    let state = scratch.0.join("state");
    let owner = DeviceKeys::generate()?;
    let (dir, credential) = enrol(&state, &owner, &names)?;
    give(&state, broker.1)?;
    let key = dir.default_key_file();
    let run = scratch.0.join("run");
    std::fs::create_dir(&run)?;
    mode(&run, 0o755)?;
    give(&run, broker.1)?;
    let tokens_socket = run.join("programs.sock");
    let creds_dir = scratch.0.join("creds");
    std::fs::create_dir(&creds_dir)?;
    mode(&creds_dir, 0o755)?;
    let creds_socket = creds_dir.join("creds.sock");
    let creds = UnixListener::bind(&creds_socket)?;
    mode(&creds_socket, 0o600)?;
    let start = |user: u32, key: &Path| start_broker(user, &state, key, &tokens_socket, &creds);

    // S22: a state that others could read, or a broker sharing a program's user, does not start.
    for (path, open, closed) in [(&state, 0o750, 0o700), (&key, 0o640, 0o600)] {
        mode(path, open)?;
        let (code, why) = refusal(start(broker.1, &key)?)?;
        assert_eq!(code, Some(1), "{why}");
        assert!(why.contains("other users"), "{why}");
        mode(path, closed)?;
    }
    give(&state, users[0].1)?;
    give(&run, users[0].1)?;
    let (_, why) = refusal(start(users[0].1, &key)?)?;
    assert!(why.contains("can read the broker's own files"), "{why}");
    give(&state, broker.1)?;
    give(&run, broker.1)?;
    // A credential socket that others could connect to is not served.
    mode(&creds_socket, 0o666)?;
    let (_, why) = refusal(start(broker.1, &key)?)?;
    assert!(why.contains("root's alone"), "{why}");
    mode(&creds_socket, 0o600)?;

    // A token each, made by the broker's user.
    let token_for = |program: &str| -> Result<String, Box<dyn Error>> {
        let out = helper_command(
            broker.1,
            &[
                "token",
                "--state-dir",
                state.to_str().ok_or("path")?,
                "--program",
                program,
            ],
        )?
        .output()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let at = text
            .find("wdt_")
            .ok_or_else(|| format!("no token: {text}"))?;
        Ok(text[at..].lines().next().unwrap_or_default().to_string())
    };
    let tokens = [token_for("shop")?, token_for("mail")?, token_for("jobs")?];

    let mut running = Running(start(broker.1, &key)?);
    wait_for(&tokens_socket, &mut running.0)?;
    let socket = tokens_socket.to_str().ok_or("path")?;

    for (me, program) in PROGRAMS.iter().enumerate() {
        for (other, theirs) in PROGRAMS.iter().enumerate() {
            for n in 0..2 {
                let answer = ask(
                    users[me].1,
                    &["fetch", socket, &tokens[me], &format!("{theirs}_key_{n}")],
                )?;
                if me == other {
                    assert_eq!(answer, format!("VALUE:{}", value_of(program, n)));
                } else {
                    assert!(
                        answer.starts_with("REFUSED:"),
                        "{program} read {theirs}: {answer}"
                    );
                }
            }
            // A token copied to another user reads nothing, not even its own program's keys.
            if me != other {
                let answer = ask(
                    users[other].1,
                    &["fetch", socket, &tokens[me], &format!("{program}_key_0")],
                )?;
                assert!(answer.starts_with("REFUSED:"), "{answer}");
            }
        }
    }
    let answer = ask(broker.1, &["fetch", socket, &tokens[0], "shop_key_0"])?;
    assert!(answer.starts_with("REFUSED:"), "{answer}");
    let made_up = format!("wdt_{}", "0".repeat(64));
    assert!(ask(users[0].1, &["fetch", socket, &made_up, "shop_key_0"])?.starts_with("REFUSED:"));

    // Another user cannot read the key, the shares, the tokens or the broker's memory.
    for path in [
        &key,
        &dir.package_file(),
        &dir.tokens_file(),
        &PathBuf::from(format!("/proc/{}/mem", running.0.id())),
        &PathBuf::from(format!("/proc/{}/environ", running.0.id())),
    ] {
        let answer = ask(users[0].1, &["read", path.to_str().ok_or("path")?])?;
        assert!(
            answer.starts_with("UNREADABLE:"),
            "{}: {answer}",
            path.display()
        );
    }
    // Nor can even the broker's own user read its memory: it is not dumpable.
    let memory = format!("/proc/{}/environ", running.0.id());
    assert!(ask(broker.1, &["read", &memory])?.starts_with("UNREADABLE:"));

    // systemd's lane: root only, and the unit and credential come from the name systemd binds.
    let creds_path = creds_socket.to_str().ok_or("path")?;
    assert_eq!(
        ask(users[0].1, &["connect", creds_path])?,
        "UNREACHABLE:PermissionDenied"
    );
    for (program, n) in [("shop", 0), ("mail", 1)] {
        let got = as_systemd(
            &creds_socket,
            &format!("/unit/{program}.service/{program}_key_{n}"),
        )?;
        assert_eq!(got, value_of(program, n).into_bytes());
    }
    for name in [
        "",
        "/unit/shop.service/mail_key_0",
        "/unit/other.service/shop_key_0",
        "/unit/shop.service/shop_key_9",
    ] {
        assert_eq!(as_systemd(&creds_socket, name)?, b"", "{name}");
    }

    // Every unit starting at once, as at boot: each is answered.
    let loads: Vec<_> = (0..24)
        .map(|_| {
            let socket = creds_socket.clone();
            std::thread::spawn(move || {
                as_systemd(&socket, "/unit/shop.service/shop_key_0").map_err(|e| e.to_string())
            })
        })
        .collect();
    for load in loads {
        let got = load.join().map_err(|_| "a load panicked")??;
        assert_eq!(got, value_of("shop", 0).into_bytes());
    }

    // Nothing on disk holds a value or a token in the clear.
    let mut files = Vec::new();
    files_under(&scratch.0, &mut files)?;
    assert!(files.len() >= 4, "{files:?}");
    for file in &files {
        let bytes = std::fs::read(file)?;
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("-value"), "{}", file.display());
        assert!(
            tokens.iter().all(|t| !text.contains(t.as_str())),
            "{}",
            file.display()
        );
        assert_eq!(
            std::fs::metadata(file)?.uid(),
            broker.1,
            "{}",
            file.display()
        );
    }

    // Revoked: nothing more is handed out and the shares leave the machine.
    let mut list = List::empty(owner.id().as_str());
    list.seq = 1;
    list.revoked.push(Entry {
        id: credential,
        at: now(),
        until: now() + 3600,
    });
    let document = scratch.0.join("revoked.json");
    std::fs::write(&document, list.to_signed(&owner)?.to_text()?)?;
    mode(&document, 0o644)?;
    // As root it would leave a list the broker cannot read: refused, and nothing changes.
    assert!(apply_revocations(&dir, &std::fs::read_to_string(&document)?, now()).is_err());
    assert!(!dir.revocations_file().exists());
    // A list that is there and cannot be read hands out nothing and erases nothing.
    std::fs::write(dir.revocations_file(), "left by another user")?;
    mode(&dir.revocations_file(), 0o600)?;
    assert!(ask(users[0].1, &["fetch", socket, &tokens[0], "shop_key_0"])?.starts_with("REFUSED:"));
    assert!(dir.package_file().exists());
    std::fs::remove_file(dir.revocations_file())?;
    assert!(ask(users[0].1, &["fetch", socket, &tokens[0], "shop_key_0"])?.starts_with("VALUE:"));
    let applied = helper_command(
        broker.1,
        &[
            "apply-revocations",
            "--state-dir",
            state.to_str().ok_or("path")?,
            "--file",
            document.to_str().ok_or("path")?,
        ],
    )?
    .output()?;
    assert!(applied.status.success(), "{applied:?}");
    assert!(ask(users[0].1, &["fetch", socket, &tokens[0], "shop_key_0"])?.starts_with("REFUSED:"));
    assert_eq!(
        as_systemd(&creds_socket, "/unit/shop.service/shop_key_0")?,
        b""
    );
    assert!(!dir.package_file().exists());
    drop(running);

    // The machine key, sealed with systemd's host key, and opened the way a unit's LoadCredentialEncrypted= would.
    let (second, _) = enrol(&scratch.0.join("second"), &owner, &names)?;
    let sealed = scratch.0.join("machine.key.cred");
    let kept = protect_key(&second.default_key_file(), &sealed)?;
    assert!(!second.default_key_file().exists());
    let held = scratch.0.join("credentials");
    std::fs::create_dir(&held)?;
    mode(&held, 0o755)?;
    let loaded = held.join(MACHINE_KEY_CREDENTIAL);
    let opened = Command::new("systemd-creds")
        .arg("decrypt")
        .arg(format!("--name={MACHINE_KEY_CREDENTIAL}"))
        .args([&sealed, &loaded])
        .status()?;
    assert!(opened.success(), "{kept:?}");
    assert!(!std::fs::read_to_string(&sealed)?.contains("workload-key"));
    // As systemd leaves a credential: root's, opened to the unit's user alone.
    chown(&loaded, Some(broker.1), Some(broker.1))?;
    mode(&loaded, 0o400)?;
    give(&scratch.0.join("second"), broker.1)?;
    let mut again = Running(start_broker(
        broker.1,
        second.root(),
        &loaded,
        &tokens_socket,
        &creds,
    )?);
    wait_for(&tokens_socket, &mut again.0)?;
    assert_eq!(
        as_systemd(&creds_socket, "/unit/jobs.service/jobs_key_1")?,
        value_of("jobs", 1).into_bytes()
    );
    println!("machine key kept as {kept:?}");
    Ok(())
}

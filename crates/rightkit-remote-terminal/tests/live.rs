//! A real sshd and tmux on Linux, with a relay in between that can cut the connection.
#![cfg(target_os = "linux")]

use std::fs;
use std::net::{SocketAddr, TcpListener as StdListener};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_remote_terminal::{
    Error, Event, HostKind, Login, Open, PrivateKey, Session, SessionName, State, Terminal,
    list_sessions, open, read_host_key,
};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::timeout;

struct Sshd {
    child: Child,
    dir: PathBuf,
    address: SocketAddr,
}

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = Command::new("tmux")
            .env("TMUX_TMPDIR", &self.dir)
            .arg("kill-server")
            .stderr(Stdio::null())
            .status();
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn keygen(path: &Path) -> PrivateKey {
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(path)
        .status()
        .expect("ssh-keygen must be installed");
    assert!(made.success());
    PrivateKey::from_openssh(fs::read(path).unwrap()).unwrap()
}

async fn sshd(tag: &str) -> (Sshd, PrivateKey) {
    let binary = "/usr/sbin/sshd";
    assert!(
        Path::new(binary).exists() && Command::new("tmux").arg("-V").output().is_ok(),
        "this test needs openssh-server and tmux installed"
    );
    let dir = std::env::temp_dir().join(format!("rk-terminal-{tag}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    // Required by sshd when started by root; harmless to fail otherwise.
    let _ = fs::create_dir_all("/run/sshd");
    keygen(&dir.join("host"));
    let client = keygen(&dir.join("client"));
    let address = StdListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let d = dir.display();
    fs::write(
        dir.join("config"),
        format!(
            "ListenAddress {address}\nHostKey {d}/host\nAuthorizedKeysFile {d}/client.pub\n\
             PidFile {d}/pid\nStrictModes no\nUsePAM no\nPasswordAuthentication no\n\
             SetEnv TMUX_TMPDIR={d} SHELL=/bin/sh PATH={d}:/usr/bin:/bin RK_KEEPER_DIR={d}/keep\n"
        ),
    )
    .unwrap();
    let child = Command::new(binary)
        .args(["-D", "-e", "-f"])
        .arg(dir.join("config"))
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let server = Sshd {
        child,
        dir,
        address,
    };
    for _ in 0..100 {
        if TcpStream::connect(address).await.is_ok() {
            return (server, client);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("sshd did not start");
}

const COUNTER: &[u8] = b"i=0; while :; do i=$((i+1)); echo tick:$i:$$:; sleep 0.2; done\r";

fn user() -> String {
    let name = Command::new("id").arg("-un").output().unwrap().stdout;
    String::from_utf8(name).unwrap().trim().to_owned()
}

fn terminal() -> Terminal {
    Terminal {
        term: "xterm-256color".to_owned(),
        cols: 80,
        rows: 24,
    }
}

type Cuts = Arc<Mutex<Vec<JoinHandle<()>>>>;

async fn relay(to: SocketAddr) -> (SocketAddr, Cuts) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let cuts: Cuts = Arc::default();
    let open = cuts.clone();
    tokio::spawn(async move {
        while let Ok((mut near, _)) = listener.accept().await {
            let copy = tokio::spawn(async move {
                let mut far = TcpStream::connect(to).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
            });
            open.lock().unwrap().push(copy);
        }
    });
    (address, cuts)
}

/// Reads until the counter passes `beyond`; returns (count, shell pid). Records states seen.
async fn tick(session: &mut Session, beyond: u64, states: &mut Vec<State>) -> (u64, u32) {
    let mut seen = String::new();
    timeout(Duration::from_secs(20), async {
        loop {
            match session.next().await.expect("terminal ended") {
                Event::State(state) => {
                    states.push(state);
                    seen.clear();
                }
                Event::Output(bytes) => seen.push_str(&String::from_utf8_lossy(&bytes)),
            }
            let found = seen.split("tick:").skip(1).filter_map(|rest| {
                let mut parts = rest.splitn(3, ':');
                let count = parts.next()?.parse::<u64>().ok()?;
                let pid = parts.next()?.parse::<u32>().ok()?;
                parts.next()?;
                Some((count, pid))
            });
            if let Some(last) = found.max()
                && last.0 > beyond
            {
                return last;
            }
        }
    })
    .await
    .expect("no counter output")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_connection_reattaches_to_the_same_process() {
    let (server, key) = sshd("tmux").await;
    let (address, cuts) = relay(server.address).await;
    let dial = move || TcpStream::connect(address);
    let host_key = read_host_key(dial().await.unwrap()).await.unwrap();
    let mut login = Login {
        user: user(),
        key: Arc::new(key),
        host_key: None,
        host: HostKind::Unix,
    };
    let unknown = list_sessions(dial, &login).await.unwrap_err();
    assert!(matches!(unknown, Error::UnknownHostKey { .. }), "{unknown}");
    login.host_key = Some(keygen(&server.dir.join("other")).public_key().clone());
    assert_eq!(
        list_sessions(dial, &login).await.unwrap_err(),
        Error::HostKeyMismatch
    );
    login.host_key = Some(host_key);
    assert_eq!(list_sessions(dial, &login).await.unwrap(), []);

    let terminal = terminal();
    let name = SessionName::new("count").unwrap();
    let missing = open(
        dial,
        login.clone(),
        Open::Resume(name.clone()),
        terminal.clone(),
    );
    assert_eq!(missing.await.err(), Some(Error::SessionGone(name.clone())));
    assert_eq!(list_sessions(dial, &login).await.unwrap(), []);

    let mut session = open(dial, login.clone(), Open::New(name.clone()), terminal)
        .await
        .unwrap();
    let mut states = Vec::new();
    assert_eq!(session.next().await, Some(Event::State(State::Connected)));
    session.input(COUNTER).unwrap();
    let (before, pid) = tick(&mut session, 2, &mut states).await;
    assert_eq!(list_sessions(dial, &login).await.unwrap(), [name]);

    for copy in cuts.lock().unwrap().drain(..) {
        copy.abort();
    }
    let (_, again) = tick(&mut session, before + 5, &mut states).await;
    assert_eq!(again, pid);
    assert_eq!(states, [State::Reattaching, State::Connected]);
}

/// Stands in for the host's `prana` command when the test binary is run by the script below.
#[test]
fn keeper_command_shim() {
    let (Ok(dir), Ok(words)) = (
        std::env::var("RK_KEEPER_DIR"),
        std::env::var("RK_KEEPER_ARGS"),
    ) else {
        return;
    };
    let words: Vec<String> = words.split(' ').skip(1).map(str::to_owned).collect();
    std::process::exit(rightkit_pty_keeper::cli(Path::new(&dir), &words).into());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_windows_host_resumes_through_its_keeper() {
    let (server, key) = sshd("keeper").await;
    let exe = std::env::current_exe().unwrap();
    let script = server.dir.join("prana");
    // The two lines dropped are the test harness's own header.
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nRK_KEEPER_ARGS=\"$*\" '{}' --exact keeper_command_shim --nocapture -q \
             --test-threads=2 | {{ read -r _; read -r _; exec cat; }}\n",
            exe.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let keep = server.dir.join("keep");
    let _keeper = rightkit_pty_keeper::serve(&keep, vec!["/bin/sh".into()]).unwrap();
    rightkit_pty_keeper::allow(&keep, true).unwrap();

    let (address, cuts) = relay(server.address).await;
    let dial = move || TcpStream::connect(address);
    let login = Login {
        user: user(),
        key: Arc::new(key),
        host_key: Some(read_host_key(dial().await.unwrap()).await.unwrap()),
        host: HostKind::Windows,
    };
    let terminal = terminal();
    let name = SessionName::new("count").unwrap();
    let missing = open(
        dial,
        login.clone(),
        Open::Resume(name.clone()),
        terminal.clone(),
    );
    assert_eq!(missing.await.err(), Some(Error::SessionGone(name.clone())));

    let mut session = open(dial, login.clone(), Open::New(name.clone()), terminal)
        .await
        .unwrap();
    let mut states = Vec::new();
    assert_eq!(session.next().await, Some(Event::State(State::Connected)));
    session.input(COUNTER).unwrap();
    let (before, pid) = tick(&mut session, 2, &mut states).await;
    assert_eq!(list_sessions(dial, &login).await.unwrap(), [name]);

    for copy in cuts.lock().unwrap().drain(..) {
        copy.abort();
    }
    let (_, again) = tick(&mut session, before + 5, &mut states).await;
    assert_eq!(again, pid);
    assert_eq!(states, [State::Reattaching, State::Connected]);
}

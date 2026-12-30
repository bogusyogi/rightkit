//! The loopback proxy, the pinned command and the token mint, with made-up credentials. The proxy is driven over a
//! real socket; only the far side of the network is stood in for.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_vault_connectors::proxy::{Asked, Credential, Gate, Proxy, Refused};
use rightkit_vault_connectors::{ConnectorError, Forward, Reply, Upstream};
use zeroize::Zeroizing;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const SECRET: &str = "synthetic-upstream-credential-0001";
const TOKEN: &str = "0123456789abcdef0123456789abcdef";

type SeenRequest = (String, String, Vec<(String, String)>);

struct Far {
    reply: Mutex<Reply>,
    seen: Mutex<Vec<SeenRequest>>,
}

impl Upstream for Far {
    fn send(&self, request: &Forward) -> Result<Reply, ConnectorError> {
        if let Ok(mut seen) = self.seen.lock() {
            seen.push((
                request.host.clone(),
                request.target.clone(),
                request.headers.clone(),
            ));
        }
        self.reply
            .lock()
            .map(|r| r.clone())
            .map_err(|_| ConnectorError::Transport)
    }
}

struct Allow;

impl Gate for Allow {
    fn admit(&self, request: &Asked<'_>) -> Result<Credential, Refused> {
        let (method, path) = (request.method, request.path);
        if method == "GET" && path.starts_with("/v1/") {
            Ok(Credential {
                header: "authorization".into(),
                prefix: "Bearer ".into(),
                secret: Zeroizing::new(SECRET.into()),
            })
        } else {
            Err("outside_grant".into())
        }
    }
}

fn start(reply: Reply) -> TestResult<(Proxy, Arc<Far>)> {
    let far = Arc::new(Far {
        reply: Mutex::new(reply),
        seen: Mutex::new(Vec::new()),
    });
    let proxy = Proxy::start("api.acme.example", TOKEN, Arc::new(Allow), far.clone())?;
    Ok((proxy, far))
}

fn ask(proxy: &Proxy, head: &str) -> TestResult<String> {
    let mut stream = TcpStream::connect(proxy.address())?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(head.as_bytes())?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    Ok(answer)
}

fn get(proxy: &Proxy, target: &str) -> TestResult<String> {
    ask(
        proxy,
        &format!("GET {target} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"),
    )
}

fn ok(body: &str) -> Reply {
    Reply {
        status: 200,
        headers: vec![("content-type".into(), "text/plain".into())],
        body: body.as_bytes().to_vec(),
    }
}

fn sent(far: &Far) -> usize {
    far.seen.lock().map(|s| s.len()).unwrap_or(usize::MAX)
}

#[test]
fn the_credential_replaces_the_proxy_token_on_the_way_out() -> TestResult {
    let (proxy, far) = start(ok("fine"))?;
    let answer = get(&proxy, "/v1/things?page=2")?;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(!answer.contains(SECRET));
    let seen = far.seen.lock().map_err(|_| "poisoned")?;
    let (host, target, headers) = seen.first().ok_or("nothing sent")?;
    assert_eq!(host, "api.acme.example");
    assert_eq!(target, "/v1/things?page=2");
    let auth: Vec<&str> = headers
        .iter()
        .filter(|(n, _)| n == "authorization")
        .map(|(_, v)| v.as_str())
        .collect();
    assert_eq!(auth, [format!("Bearer {SECRET}")]);
    assert!(!headers.iter().any(|(_, v)| v.contains(TOKEN)));
    Ok(())
}

#[test]
fn a_redirect_to_another_host_is_refused_and_one_on_the_host_stays_behind_the_gate() -> TestResult {
    for away in [
        "https://evil.example/v1/x",
        "//evil.example/v1/x",
        "http://api.acme.example/v1/x",
        "https://api.acme.example.evil.example/v1/x",
    ] {
        let (proxy, far) = start(Reply {
            status: 302,
            headers: vec![("location".into(), away.into())],
            body: Vec::new(),
        })?;
        let answer = get(&proxy, "/v1/a")?;
        assert!(answer.starts_with("HTTP/1.1 502"), "{away}: {answer}");
        assert!(!answer.contains("evil.example"), "{answer}");
        assert_eq!(sent(&far), 1, "the redirect was not followed");
    }
    let (proxy, _far) = start(Reply {
        status: 302,
        headers: vec![("location".into(), "https://api.acme.example/v1/b".into())],
        body: Vec::new(),
    })?;
    let answer = get(&proxy, "/v1/a")?;
    assert!(answer.contains("location: /v1/b\r\n"), "{answer}");
    Ok(())
}

#[test]
fn an_echoed_credential_is_removed_and_an_unreadable_body_is_refused() -> TestResult {
    let (proxy, far) = start(Reply {
        status: 401,
        headers: vec![
            ("x-echo".into(), format!("Bearer {SECRET}")),
            ("set-cookie".into(), "session=abc".into()),
        ],
        body: format!("you sent {SECRET}").into_bytes(),
    })?;
    let answer = get(&proxy, "/v1/a")?;
    assert!(!answer.contains(SECRET), "{answer}");
    assert!(!answer.contains("session=abc"), "{answer}");
    if let Ok(mut reply) = far.reply.lock() {
        *reply = Reply {
            status: 200,
            headers: vec![("content-encoding".into(), "gzip".into())],
            body: vec![1, 2, 3],
        };
    }
    assert!(get(&proxy, "/v1/a")?.starts_with("HTTP/1.1 502"));
    Ok(())
}

#[test]
fn nothing_is_sent_without_the_token_off_the_host_or_outside_the_grant() -> TestResult {
    let (proxy, far) = start(ok("fine"))?;
    let refused = [
        "GET /v1/a HTTP/1.1\r\n\r\n".to_string(),
        "GET /v1/a HTTP/1.1\r\nAuthorization: Bearer wrong\r\n\r\n".to_string(),
        format!("GET https://evil.example/v1/a HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"),
        format!("GET /v1/../admin HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"),
        format!("GET /v1/%2e%2e/admin HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"),
        format!("DELETE /v1/a HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"),
        format!("GET /admin HTTP/1.1\r\nX-Ward-Proxy-Token: {TOKEN}\r\n\r\n"),
    ];
    for head in &refused {
        let answer = ask(&proxy, head)?;
        assert!(answer.starts_with("HTTP/1.1 4"), "{answer}");
        assert!(!answer.contains(SECRET));
    }
    assert_eq!(sent(&far), 0);
    Ok(())
}

#[test]
fn headers_that_redirect_a_request_or_cut_an_answer_are_not_passed_on() -> TestResult {
    let (proxy, far) = start(ok("fine"))?;
    ask(
        &proxy,
        &format!("GET /v1/a HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\nRange: bytes=0-4\r\nX-HTTP-Method-Override: DELETE\r\nX-Original-URL: /admin\r\nX-Forwarded-Host: evil.example\r\n\r\n"),
    )?;
    let seen = far.seen.lock().map_err(|_| "poisoned")?;
    let (_, _, headers) = seen.first().ok_or("nothing sent")?;
    for name in [
        "range",
        "x-http-method-override",
        "x-original-url",
        "x-forwarded-host",
    ] {
        assert!(!headers.iter().any(|(n, _)| n == name), "{name}");
    }
    Ok(())
}

#[test]
fn a_stopped_proxy_answers_nothing() -> TestResult {
    let (proxy, far) = start(ok("fine"))?;
    let address = proxy.address();
    proxy.stop();
    std::thread::sleep(Duration::from_millis(100));
    let after = TcpStream::connect_timeout(&address, Duration::from_millis(300));
    assert!(after.is_err(), "the port is still open");
    assert_eq!(sent(&far), 0);
    Ok(())
}

#[cfg(unix)]
mod pinned {
    use super::*;
    use rightkit_vault_connectors::pinned::Pinned;
    use std::os::unix::fs::PermissionsExt;

    fn script(name: &str, text: &str) -> TestResult<Pinned> {
        let dir = std::env::temp_dir().join(format!("rkvc-pinned-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let program = dir.join("tool.sh");
        std::fs::write(&program, text)?;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700))?;
        Ok(Pinned {
            program,
            args: Vec::new(),
            cwd: dir,
            variable: "API_TOKEN".into(),
        })
    }

    #[test]
    fn the_program_gets_the_credential_and_the_output_does_not() -> TestResult {
        let pinned = script(
            "run",
            "#!/bin/sh\necho \"have ${#API_TOKEN}\"\necho \"$API_TOKEN\"\nprintf %s \"$API_TOKEN\" | base64 >&2\nenv | grep -c . \nexit 3\n",
        )?;
        let hash = pinned.hash()?;
        let out = pinned.run(&hash, SECRET, Duration::from_secs(10), &|| false)?;
        assert_eq!(out.exit_code, Some(3));
        assert!(
            out.stdout.contains(&format!("have {}", SECRET.len())),
            "{out:?}"
        );
        assert!(!out.stdout.contains(SECRET), "{out:?}");
        assert!(!out.stderr.contains("c3ludGhldGlj"), "{out:?}");
        std::fs::remove_dir_all(&pinned.cwd)?;
        Ok(())
    }

    #[test]
    fn a_changed_program_or_named_file_does_not_run() -> TestResult {
        let mut pinned = script("changed", "#!/bin/sh\ncat \"$1\"\n")?;
        std::fs::write(pinned.cwd.join("input"), "one")?;
        pinned.args = vec!["input".into()];
        let hash = pinned.hash()?;
        std::fs::write(pinned.cwd.join("input"), "two")?;
        assert!(pinned
            .run(&hash, SECRET, Duration::from_secs(10), &|| false)
            .is_err());
        std::fs::write(pinned.cwd.join("input"), "one")?;
        assert!(pinned
            .run(&hash, SECRET, Duration::from_secs(10), &|| false)
            .is_ok());
        std::fs::write(&pinned.program, "#!/bin/sh\necho \"$API_TOKEN\"\n")?;
        assert!(pinned
            .run(&hash, SECRET, Duration::from_secs(10), &|| false)
            .is_err());
        std::fs::remove_dir_all(&pinned.cwd)?;
        Ok(())
    }

    #[test]
    fn a_running_command_is_ended_when_it_is_stopped() -> TestResult {
        let pinned = script("stop", "#!/bin/sh\nsleep 30\n")?;
        let hash = pinned.hash()?;
        let started = std::time::Instant::now();
        let out = pinned.run(&hash, SECRET, Duration::from_secs(60), &|| true)?;
        assert!(out.exit_code.is_none() && started.elapsed() < Duration::from_secs(10));
        std::fs::remove_dir_all(&pinned.cwd)?;
        Ok(())
    }

    #[test]
    fn a_variable_that_would_steer_the_loader_is_refused() -> TestResult {
        let mut pinned = script("env", "#!/bin/sh\n")?;
        for name in ["LD_PRELOAD", "PATH", "lower", ""] {
            pinned.variable = name.into();
            assert!(pinned.hash().is_err(), "{name}");
        }
        std::fs::remove_dir_all(&pinned.cwd)?;
        Ok(())
    }
}

#[cfg(unix)]
mod mint {
    use super::*;
    use rightkit_vault_connectors::mint::{github_installation_token, GithubScope};

    fn throwaway_key() -> TestResult<Zeroizing<String>> {
        let out = std::process::Command::new("openssl")
            .args([
                "genpkey",
                "-algorithm",
                "RSA",
                "-pkeyopt",
                "rsa_keygen_bits:2048",
            ])
            .output()?;
        assert!(out.status.success(), "openssl could not make a test key");
        Ok(Zeroizing::new(String::from_utf8(out.stdout)?))
    }

    #[test]
    fn a_token_is_minted_with_the_granted_scope_and_never_with_everything() -> TestResult {
        let key = throwaway_key()?;
        let far = Far {
            reply: Mutex::new(Reply {
                status: 201,
                headers: Vec::new(),
                body: br#"{"token":"ghs_synthetic","expires_at":"1970-01-12T14:46:40Z"}"#.to_vec(),
            }),
            seen: Mutex::new(Vec::new()),
        };
        let mut scope = GithubScope {
            app_id: "12345".into(),
            installation_id: "678".into(),
            permissions: [("contents".to_string(), "read".to_string())].into(),
            repositories: vec!["demo".into()],
        };
        let minted = github_installation_token(&far, &scope, &key, 1_000_000)?;
        assert_eq!(minted.token.as_str(), "ghs_synthetic");
        let seen = far.seen.lock().map_err(|_| "poisoned")?;
        let (host, target, headers) = seen.first().ok_or("nothing sent")?;
        assert_eq!(host, "api.github.com");
        assert_eq!(target, "/app/installations/678/access_tokens");
        assert!(headers.iter().all(|(_, v)| !v.contains("PRIVATE KEY")));
        drop(seen);
        // A token that would outlive an hour is not handed on.
        assert!(github_installation_token(&far, &scope, &key, 100).is_err());
        scope.permissions.clear();
        assert!(github_installation_token(&far, &scope, &key, 1_000_000).is_err());
        assert_eq!(sent(&far), 2);
        Ok(())
    }
}

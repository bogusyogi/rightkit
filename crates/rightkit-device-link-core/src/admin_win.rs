//! The client of the elevated Windows service that runs a phone-approved command: it checks that the
//! installed service program answers the pipe before anything is sent. The host names the service.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::admin_keys::KeyEdit;
use crate::phone_admin::{
    AdminBinding, AdminFailure, AdminOutcome, AdminRequest, Elevator, Secret,
};
use crate::phone_service::PhoneError;

const REPLY_MAX: u64 = 4 * 1024 * 1024;
const ERROR_PIPE_BUSY: i32 = 231;
const BUSY_TRIES: u32 = 30;
const PING_BUSY_TRIES: u32 = 5;
const PING_DEADLINE: Duration = Duration::from_secs(1);
/// Longer than the service waits for the command to end before it answers.
const STOP_DEADLINE: Duration = Duration::from_secs(45);

/// What the host's installed service is called. No field has a default.
#[derive(Clone, Copy, Debug)]
pub struct WindowsService {
    /// The app's name in messages.
    pub app: &'static str,
    /// A local pipe, `\\.\pipe\<name>`.
    pub pipe: &'static str,
    /// The service program's path under `%ProgramFiles%`.
    pub program: &'static str,
    /// The service program's file name, looked for beside the running program.
    pub file: &'static str,
    /// The command a refusal tells the owner to run to install the service.
    pub install_command: &'static str,
    /// The service's log, named when a command's outcome is unknown.
    pub log: &'static str,
    pub ping_thread: &'static str,
}

enum Exchange {
    NotSent(PhoneError),
    Unknown,
}

pub type OwnerKeyRow = (String, String, String);

pub struct WinElevator(pub &'static WindowsService);

fn wipe(bytes: &mut [u8]) {
    rightkit_crypto::wipe(bytes);
}

impl WindowsService {
    pub fn service_image(&self) -> PathBuf {
        PathBuf::from(
            rightkit_env::var("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".to_string()),
        )
        .join(self.program)
    }

    fn not_installed(&self) -> PhoneError {
        PhoneError::new(
            "service_not_installed",
            format!(
                "the elevated {} service is not installed on this computer (run `{}` there once; it asks for one Windows confirmation)",
                self.app, self.install_command
            ),
        )
    }

    fn server_is_service(&self, pipe: &File) -> bool {
        let Some(server) = rightkit_sys::win_token::pipe_server(pipe) else {
            return false;
        };
        let account_ok = server
            .user_sid
            .as_deref()
            .is_none_or(|sid| sid == "S-1-5-18");
        account_ok
            && server.image.is_some_and(|image| {
                image.eq_ignore_ascii_case(&self.service_image().to_string_lossy())
            })
    }

    fn connect(&self, busy_tries: u32) -> Result<File, PhoneError> {
        for _ in 0..busy_tries {
            match OpenOptions::new().access_mode(0x0012_019b).open(self.pipe) {
                Ok(pipe) => {
                    return if self.server_is_service(&pipe) {
                        Ok(pipe)
                    } else {
                        Err(PhoneError::new(
                            "service_untrusted",
                            format!(
                                "something other than the installed {} service answers on the admin pipe; nothing was sent",
                                self.app
                            ),
                        ))
                    };
                }
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    rightkit_wait::named("the busy admin pipe to free up")
                        .settle(Duration::from_millis(100));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Err(self.not_installed());
                }
                Err(e) => {
                    return Err(PhoneError::retry(
                        "service_unreachable",
                        format!(
                            "cannot reach the elevated {} service ({})",
                            self.app,
                            e.kind()
                        ),
                    ));
                }
            }
        }
        Err(PhoneError::retry(
            "service_busy",
            format!("the elevated {} service is busy", self.app),
        ))
    }

    fn exchange(&self, request: Value, password: Option<&Secret>) -> Result<Value, Exchange> {
        self.exchange_with(request, password, BUSY_TRIES)
    }

    fn ping(&'static self) -> Result<Value, Exchange> {
        static IN_FLIGHT: AtomicBool = AtomicBool::new(false);
        let claimed = rightkit_wait::named("the admin ping already in flight").poll_until(
            Instant::now() + PING_DEADLINE,
            Duration::from_millis(20),
            || {
                IN_FLIGHT
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .ok()
            },
        );
        if claimed.is_none() {
            return Err(Exchange::Unknown);
        }
        let (tx, rx) = mpsc::channel();
        let started = std::thread::Builder::new()
            .name(self.ping_thread.into())
            .spawn(move || {
                let reply =
                    self.exchange_with(json!({ "v": 1, "op": "ping" }), None, PING_BUSY_TRIES);
                IN_FLIGHT.store(false, Ordering::SeqCst);
                match tx.send(reply) {
                    Ok(()) | Err(mpsc::SendError(_)) => {}
                }
            });
        if started.is_err() {
            IN_FLIGHT.store(false, Ordering::SeqCst);
            return Err(Exchange::Unknown);
        }
        rx.recv_timeout(PING_DEADLINE)
            .unwrap_or(Err(Exchange::Unknown))
    }

    fn exchange_with(
        &self,
        request: Value,
        password: Option<&Secret>,
        busy_tries: u32,
    ) -> Result<Value, Exchange> {
        self.exchange_unless(request, password, busy_tries, &AtomicBool::new(false))
    }

    /// [`Self::exchange_with`] that sends nothing once `stop` is set: the wait for a busy pipe can
    /// be long, so it is asked again after it.
    fn exchange_unless(
        &self,
        request: Value,
        password: Option<&Secret>,
        busy_tries: u32,
        stop: &AtomicBool,
    ) -> Result<Value, Exchange> {
        let mut pipe = self.connect(busy_tries).map_err(Exchange::NotSent)?;
        if stop.load(Ordering::SeqCst) {
            return Err(Exchange::NotSent(PhoneError::new(
                "revoked",
                "the owner switched this phone's administrator access off; nothing ran",
            )));
        }
        let base = serde_json::to_vec(&request).map_err(|_| {
            Exchange::NotSent(PhoneError::new("invalid", "the request cannot be encoded"))
        })?;
        let secret = password.map_or(&[][..], |s| s.bytes());
        let mut body = Vec::with_capacity(base.len() + secret.len() * 6 + 32);
        body.extend_from_slice(&base[..base.len() - 1]);
        if password.is_some() {
            body.extend_from_slice(b",\"password\":\"");
            for &byte in secret {
                match byte {
                    b'"' => body.extend_from_slice(b"\\\""),
                    b'\\' => body.extend_from_slice(b"\\\\"),
                    0..=0x1f => body.extend_from_slice(format!("\\u{byte:04x}").as_bytes()),
                    _ => body.push(byte),
                }
            }
            body.push(b'"');
        }
        body.extend_from_slice(b"}\n");
        let wrote = pipe.write_all(&body).and_then(|()| pipe.flush());
        wipe(&mut body);
        wrote.map_err(|_| Exchange::Unknown)?;
        let mut line = Vec::new();
        BufReader::new((&pipe).take(REPLY_MAX))
            .read_until(b'\n', &mut line)
            .map_err(|_| Exchange::Unknown)?;
        serde_json::from_slice(&line).map_err(|_| Exchange::Unknown)
    }

    /// Has the service end this phone's command, and returns once it has ended. With no service
    /// installed and running, nothing of it runs.
    fn stop_phone(&'static self, phone_id: &str) -> Result<(), PhoneError> {
        let (tx, rx) = mpsc::channel();
        let request = json!({ "v": 1, "op": "stop", "phoneId": phone_id });
        std::thread::Builder::new()
            .name("admin-stop".into())
            .spawn(move || {
                let reply = self.exchange(request, None);
                match tx.send(reply) {
                    Ok(()) | Err(mpsc::SendError(_)) => {}
                }
            })
            .map_err(|_| self.unanswered())?;
        match rx.recv_timeout(STOP_DEADLINE) {
            Ok(Ok(reply)) if reply.get("ok") == Some(&Value::Bool(true)) => Ok(()),
            Ok(Ok(reply)) => Err(self.refused(&reply)),
            Ok(Err(Exchange::NotSent(e))) if e.code == self.not_installed().code => Ok(()),
            Ok(Err(Exchange::NotSent(e))) => Err(e),
            Ok(Err(Exchange::Unknown)) | Err(_) => Err(self.unanswered()),
        }
    }

    fn refused(&self, reply: &Value) -> PhoneError {
        let code = reply
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("failed");
        let message = reply.get("message").and_then(Value::as_str).map_or_else(
            || format!("the elevated {} service refused the request", self.app),
            str::to_string,
        );
        PhoneError::new(code, message)
    }

    fn unanswered(&self) -> PhoneError {
        PhoneError::retry(
            "service_unreachable",
            format!("the elevated {} service did not answer", self.app),
        )
    }

    pub fn status(&'static self) -> (bool, bool, String) {
        let installed = self.service_image().is_file();
        match WinElevator(self).ready() {
            Ok(()) => (installed, true, "running".to_string()),
            Err(e) => (installed, false, e.message),
        }
    }

    pub fn service_source(&self) -> Option<PathBuf> {
        let beside = std::env::current_exe().ok()?.parent()?.join(self.file);
        beside.is_file().then_some(beside)
    }

    pub fn elevate(&self, exe: &std::path::Path, arguments: &str) -> Result<(), PhoneError> {
        let handed_over = rightkit_sys::win_token::run_elevated_hidden(exe, arguments);
        if handed_over {
            Ok(())
        } else {
            Err(PhoneError::new(
                "elevation_declined",
                "Windows did not run the elevated step (the confirmation was declined or not allowed for this account)",
            ))
        }
    }

    pub fn enrolled_keys(&self) -> Result<Vec<(String, String, bool)>, PhoneError> {
        let reply = match self.exchange(json!({ "v": 1, "op": "keys" }), None) {
            Ok(reply) => reply,
            Err(Exchange::NotSent(e)) => return Err(e),
            Err(Exchange::Unknown) => {
                return Err(self.unanswered());
            }
        };
        if reply.get("ok") != Some(&Value::Bool(true)) {
            return Err(self.refused(&reply));
        }
        let text =
            |k: &Value, key: &str| k.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        Ok(reply
            .get("keys")
            .and_then(Value::as_array)
            .map(|keys| {
                keys.iter()
                    .map(|k| {
                        (
                            text(k, "keyId"),
                            text(k, "deviceId"),
                            k.get("revoked").and_then(Value::as_bool) == Some(true),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    pub fn verify_signature(
        &self,
        phone_id: &str,
        computer_id: &str,
        key_id: &str,
        message: &[u8],
        sig_hex: &str,
    ) -> Result<(), PhoneError> {
        let request = json!({
            "v": 1, "op": "verify", "keyId": key_id, "deviceId": phone_id,
            "computerId": computer_id, "sig": sig_hex,
            "message": message.iter().map(|b| format!("{b:02x}")).collect::<String>(),
        });
        let reply = match self.exchange(request, None) {
            Ok(reply) => reply,
            Err(Exchange::NotSent(e)) => return Err(e),
            Err(Exchange::Unknown) => {
                return Err(PhoneError::retry(
                    "service_unreachable",
                    format!(
                        "the elevated {} service did not answer; nothing was approved",
                        self.app
                    ),
                ));
            }
        };
        if reply.get("ok") == Some(&Value::Bool(true)) {
            Ok(())
        } else {
            Err(self.refused(&reply))
        }
    }

    pub fn owner_keys(&self) -> Result<Option<Vec<OwnerKeyRow>>, PhoneError> {
        if !self.service_image().is_file() {
            return Ok(None);
        }
        let reply = match self.exchange(json!({ "v": 1, "op": "owner_keys" }), None) {
            Ok(reply) => reply,
            Err(Exchange::NotSent(e)) => return Err(e),
            Err(Exchange::Unknown) => {
                return Err(self.unanswered());
            }
        };
        if reply.get("ok") != Some(&Value::Bool(true)) {
            return Err(self.refused(&reply));
        }
        let text =
            |k: &Value, key: &str| k.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        Ok(Some(
            reply
                .get("keys")
                .and_then(Value::as_array)
                .map(|keys| {
                    keys.iter()
                        .map(|k| (text(k, "keyId"), text(k, "device"), text(k, "publicKey")))
                        .collect()
                })
                .unwrap_or_default(),
        ))
    }

    pub fn owner_keys_change(&self, arguments: &str) -> Result<(), PhoneError> {
        self.elevate(&self.service_image(), arguments)
    }
}

/// Why installing or removing the service did not finish.
#[derive(Debug)]
pub enum InstallFailure {
    /// The service program is not beside the running program.
    NoSource,
    Elevation(PhoneError),
    /// The elevated step ran and the service did not reach the state within a minute.
    NotSettled,
}

/// Why a key change did not finish.
#[derive(Debug)]
pub enum KeyEditFailure {
    Elevation(PhoneError),
    /// The service did not record the change within a minute.
    NotRecorded,
}

const SETTLE_STEP: Duration = Duration::from_millis(500);
const SETTLE_WAIT: Duration = Duration::from_secs(60);

impl WindowsService {
    fn settled(&'static self, installing: bool) -> bool {
        rightkit_wait::named("the elevated service step to take effect")
            .poll_until(Instant::now() + SETTLE_WAIT, SETTLE_STEP, || {
                let (installed, running, _) = self.status();
                ((installing && running) || (!installing && !installed)).then_some(())
            })
            .is_some()
    }

    /// Installs the service for `owner_sid` behind one Windows confirmation and waits for it.
    pub fn install(&'static self, owner_sid: &str) -> Result<(), InstallFailure> {
        let source = self.service_source().ok_or(InstallFailure::NoSource)?;
        self.elevate(&source, &format!("install --owner {owner_sid}"))
            .map_err(InstallFailure::Elevation)?;
        if self.settled(true) {
            Ok(())
        } else {
            Err(InstallFailure::NotSettled)
        }
    }

    /// Removes the service behind one Windows confirmation and waits for it to go.
    pub fn uninstall(&'static self) -> Result<(), InstallFailure> {
        let source = self
            .service_source()
            .unwrap_or_else(|| self.service_image());
        self.elevate(&source, "uninstall")
            .map_err(InstallFailure::Elevation)?;
        if self.settled(false) {
            Ok(())
        } else {
            Err(InstallFailure::NotSettled)
        }
    }

    /// Runs each step of `edit` elevated and waits until the service answers with it recorded.
    pub fn apply_key_edit(&self, edit: &KeyEdit<'_>) -> Result<(), KeyEditFailure> {
        let image = self.service_image();
        for (step, arguments) in edit.steps().iter().enumerate() {
            self.elevate(&image, arguments)
                .map_err(KeyEditFailure::Elevation)?;
            let seen = rightkit_wait::named("the service to record the key change")
                .poll_until(Instant::now() + SETTLE_WAIT, SETTLE_STEP, || {
                    self.enrolled_keys()
                        .is_ok_and(|rows| edit.recorded(step, &rows))
                        .then_some(())
                })
                .is_some();
            if !seen {
                return Err(KeyEditFailure::NotRecorded);
            }
        }
        Ok(())
    }
}

/// The service as the one that holds the owner-approval keys.
impl rightkit_owner_approvals::OwnerKeyService for WindowsService {
    fn owner_keys(
        &self,
    ) -> std::result::Result<Option<Vec<rightkit_owner_approvals::OwnerKeyEntry>>, String> {
        self.owner_keys().map_err(|e| e.message)
    }

    fn service_installed(&self) -> bool {
        self.service_image().is_file()
    }

    fn change_owner_keys(&self, args: &str) -> std::result::Result<(), String> {
        self.owner_keys_change(args).map_err(|e| e.message)
    }

    fn phone_keys(
        &self,
    ) -> std::result::Result<Vec<(String, String, bool)>, rightkit_owner_approvals::PhoneError>
    {
        self.enrolled_keys()
    }

    fn verify_phone_signature(
        &self,
        phone_id: &str,
        computer_id: &str,
        key_id: &str,
        message: &[u8],
        signature_hex: &str,
    ) -> std::result::Result<(), rightkit_owner_approvals::PhoneError> {
        self.verify_signature(phone_id, computer_id, key_id, message, signature_hex)
    }
}

impl Elevator for WinElevator {
    fn switch_off(&self, phone_id: &str) -> Result<(), PhoneError> {
        self.0.stop_phone(phone_id)
    }
    fn mode(&self) -> &'static str {
        "service"
    }

    fn needs_password(&self) -> bool {
        true
    }

    fn requires_signature(&self) -> bool {
        true
    }

    fn ready(&self) -> Result<(), PhoneError> {
        match self.0.ping() {
            Ok(reply) if reply.get("ok") == Some(&Value::Bool(true)) => Ok(()),
            Ok(reply) => Err(self.0.refused(&reply)),
            Err(Exchange::NotSent(e)) => Err(e),
            Err(Exchange::Unknown) => Err(self.0.unanswered()),
        }
    }

    fn resolve(
        &self,
        argv: &[String],
        cwd: Option<&str>,
    ) -> Result<(Vec<String>, String, String), PhoneError> {
        let reply = match self.0.exchange(
            json!({ "v": 1, "op": "check", "argv": argv, "cwd": cwd }),
            None,
        ) {
            Ok(reply) => reply,
            Err(Exchange::NotSent(e)) => return Err(e),
            Err(Exchange::Unknown) => {
                return Err(self.0.unanswered());
            }
        };
        if reply.get("ok") != Some(&Value::Bool(true)) {
            return Err(self.0.refused(&reply));
        }
        let text = |key: &str| reply.get(key).and_then(Value::as_str).map(str::to_string);
        let argv: Option<Vec<String>> = reply.get("argv").and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        });
        match (argv, text("cwd"), text("program")) {
            (Some(argv), Some(cwd), Some(program)) if !argv.is_empty() => Ok((argv, cwd, program)),
            _ => Err(PhoneError::new(
                "service_unreachable",
                format!(
                    "the elevated {app} service answered something {app} cannot read",
                    app = self.0.app
                ),
            )),
        }
    }

    fn run(
        &self,
        _request: &AdminRequest,
        _secret: Option<Secret>,
    ) -> Result<AdminOutcome, AdminFailure> {
        Err(AdminFailure::Failed(PhoneError::new(
            "admin_unavailable",
            format!(
                "the elevated {} service needs the approved command's digest",
                self.0.app
            ),
        )))
    }

    fn run_bound(
        &self,
        request: &AdminRequest,
        bound: &AdminBinding,
        secret: Option<Secret>,
    ) -> Result<AdminOutcome, AdminFailure> {
        let fail = |e: PhoneError| AdminFailure::Failed(e);
        let secret = secret
            .ok_or_else(|| fail(PhoneError::new("password_required", "no password was sent")))?;
        if bound.cancel.load(Ordering::SeqCst) {
            return Err(fail(PhoneError::new(
                "revoked",
                "the owner switched this phone's administrator access off; nothing ran",
            )));
        }
        let approval = bound.approval.as_ref().ok_or_else(|| {
            fail(PhoneError::new(
                "signature_required",
                "the phone's signed approval is missing; nothing ran",
            ))
        })?;
        let line = json!({
            "v": 1,
            "op": "run",
            "id": bound.id,
            "machine": bound.machine,
            "argv": request.argv,
            "cwd": request.cwd.clone().unwrap_or_default(),
            "program": bound.program,
            "hash": bound.hash,
            "issuedMs": bound.created_ms,
            "sig": approval.sig,
            "keyId": approval.key_id,
            "nonce": approval.nonce,
            "expiresMs": approval.expires_ms,
            "phoneId": approval.phone_id,
            "computerId": approval.computer_id,
        });
        let reply = match self
            .0
            .exchange_unless(line, Some(&secret), BUSY_TRIES, &bound.cancel)
        {
            Ok(reply) => reply,
            Err(Exchange::NotSent(e)) => return Err(fail(e)),
            Err(Exchange::Unknown) => {
                return Err(fail(PhoneError::new(
                    "unknown",
                    format!(
                        "the elevated {} service did not answer after the command was sent: it may or may not have run (see {}); it is not run again",
                        self.0.app, self.0.log
                    ),
                )));
            }
        };
        if reply.get("ok") != Some(&Value::Bool(true)) {
            return Err(
                if reply.get("code").and_then(Value::as_str) == Some("wrong_password") {
                    AdminFailure::WrongPassword
                } else {
                    fail(self.0.refused(&reply))
                },
            );
        }
        let text = |key: &str| {
            reply
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        Ok(AdminOutcome {
            exit_code: reply
                .get("exitCode")
                .and_then(Value::as_i64)
                .map(|c| c as i32),
            stdout: text("stdout"),
            stderr: text("stderr"),
            truncated: reply.get("truncated").and_then(Value::as_bool) == Some(true),
            timed_out: reply.get("timedOut").and_then(Value::as_bool) == Some(true),
        })
    }
}

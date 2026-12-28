//! SSH and owner run requests between the owner's own computers, served and sent.

use std::io::Write;
use std::net::TcpListener;
use std::sync::{Arc, Weak};
use std::time::Instant;

use rightkit_mesh::devicelink::PairedDevice;
use rightkit_mesh::devicelink::guest_duty::{self, Named};
use rightkit_mesh::devicelink::policy::is_phone_platform;
use rightkit_mesh::devicelink::wire::unhex;
use rightkit_mesh::link_call;
use rightkit_mesh::tcp_tunnel::{self, FarRefusal, TunnelEnd, TunnelLimits};
use rightkit_mesh::{BlockingStream, PeerInfo, PeerTrust, RegistryTrust, StreamService};
use rightkit_send::mesh::MeshLink;
use serde_json::{Value, json};

use crate::consts::{
    MESH_CALL_WAIT, MESH_DIAL_WAIT, OWNER_RUN_FRAME_MAX, SSH_BUF, SSH_CLI_WAIT,
    SSH_LOCAL_CONNECT_WAIT, SSH_PORT, SSH_READ_WAIT, SSH_STATUS_WAIT, SSH_WRITE_WAIT,
};
use crate::error::{HostError, str_param};
use crate::inbound::answer_of;
use crate::log;
use crate::ports::{Ports, RunVia, Say};
use crate::relay_admission::peer_gone_frame;
use crate::settings::phone_settings;
use crate::share_link::{HostLink, mesh_device};
use crate::shared::Shared;
use crate::util::{audit, short};

/// The tool of a run request that names none.
const OWNER_RUN_TOOL: &str = "owner.run";

fn ssh_log(side: &str, device_id: &str, outcome: &str, reason: Option<&str>, started: Instant) {
    let fields = tcp_tunnel::log_fields(side, device_id, outcome, reason, started);
    if outcome == "ok" {
        log::info("device.mesh.ssh", fields);
    } else {
        log::warn("device.mesh.ssh", fields);
    }
}

const SSH_LIMITS: TunnelLimits = TunnelLimits {
    local_connect: SSH_LOCAL_CONNECT_WAIT,
    status: SSH_STATUS_WAIT,
    client: SSH_CLI_WAIT,
    read: SSH_READ_WAIT,
    write: SSH_WRITE_WAIT,
    buffer_bytes: SSH_BUF,
    thread_name: "ssh-tunnel-up",
};

fn ssh_end(side: &str, device_id: &str, end: TunnelEnd, started: Instant) {
    let (outcome, reason) = end.outcome();
    ssh_log(side, device_id, outcome, reason, started);
}

pub(crate) struct SshService {
    pub(crate) trust: Arc<RegistryTrust>,
    pub(crate) p: Arc<Ports>,
}

impl StreamService for SshService {
    fn serve(&self, peer: [u8; 32], stream: BlockingStream) {
        let started = Instant::now();
        let info = match self.trust.peer(&peer) {
            Ok(info) => info,
            Err(error) => {
                log::step_failed("device.registry.read", error);
                None
            }
        };
        let device = info
            .as_ref()
            .map(|i| i.device_id.clone())
            .unwrap_or_default();
        let link = HostLink {
            trust: self.trust.clone(),
            p: self.p.clone(),
        };
        // Decided before the tunnel opens: a refused peer never reaches the local port.
        let owner = info.as_ref().is_some_and(|i| !i.guest) && link.own_computer(&device);
        // A phone is carried only when its terminal is switched on for this pairing.
        let terminal = info
            .as_ref()
            .is_some_and(|i| !i.guest && is_phone_platform(&i.platform))
            && phone_settings(&self.p).enabled
            && link
                .pairing_id(&device)
                .is_some_and(|pairing| self.p.phone.terminal_allowed(&device, &pairing));
        let end = tcp_tunnel::serve(
            stream,
            owner || terminal,
            SSH_PORT,
            SSH_LIMITS,
            log::peer_gone,
            |set| log::note_io("set_nodelay", set),
        );
        ssh_end("serve", &device, end, started);
    }
}

fn ssh_local_session(
    listener: TcpListener,
    token: String,
    stream: BlockingStream,
    device: String,
    started: Instant,
) {
    let end = tcp_tunnel::carry_local(
        listener,
        &token,
        stream,
        SSH_LIMITS,
        |gap| {
            rightkit_wait::named("devicelink_host ssh_local_session pause").settle(gap);
        },
        |set| log::note_io("set_nodelay", set),
    );
    ssh_end("connect", &device, end, started);
}

pub(crate) struct OwnerRunService {
    pub(crate) shared: Weak<Shared>,
    pub(crate) trust: Arc<RegistryTrust>,
    pub(crate) p: Arc<Ports>,
}

impl OwnerRunService {
    /// Only for a peer that already passed the owner gate: the body is not parsed before it.
    fn answer(&self, info: &PeerInfo, body: &[u8]) -> Result<Value, HostError> {
        let mut params: Value = serde_json::from_slice(body)
            .map_err(|_| HostError::params("the run request is not JSON"))?;
        let object = params
            .as_object_mut()
            .ok_or_else(|| HostError::params("the run request is not an object"))?;
        object.remove("device");
        let shared = self
            .shared
            .upgrade()
            .ok_or_else(|| HostError::retry("mesh_off", "the device link is stopping"))?;
        let (machine, phone) = shared.owner_run_context();
        let name = mesh_device(info).name;
        let via = RunVia {
            device_id: &info.device_id,
            name: &name,
        };
        let own_id = self.p.live.own_id().unwrap_or_default();
        self.p.work.run(&params, &machine, phone, &own_id, via)
    }
}

impl StreamService for OwnerRunService {
    fn serve(&self, peer: [u8; 32], mut stream: BlockingStream) {
        let info = self.trust.peer(&peer);
        let link = HostLink {
            trust: self.trust.clone(),
            p: self.p.clone(),
        };
        stream.control().set_timeout(MESH_CALL_WAIT);
        let body = match rightkit_sidecar::length_prefixed::read_frame_bytes(
            &mut stream,
            OWNER_RUN_FRAME_MAX,
        ) {
            Ok(Some(body)) => body,
            _ => return,
        };
        let answer = match info {
            Ok(Some(info)) if !info.guest && link.own_computer(&info.device_id) => {
                self.answer(&info, &body)
            }
            Ok(info) => {
                let device = info.map(|i| i.device_id).unwrap_or_default();
                audit(
                    "owner_run.remote_refused",
                    json!({ "device": short(&device), "reason": "not_owner_device" }),
                );
                Err(HostError::new(
                    "refused_by_device",
                    "that computer does not list this one as one of its own computers, so it takes no run requests from it",
                ))
            }
            Err(error) => {
                log::step_failed("device.registry.read", error);
                audit(
                    "owner_run.remote_refused",
                    json!({ "device": "", "reason": "state_unavailable" }),
                );
                Err(HostError::retry(
                    "state_unavailable",
                    "that computer cannot read its device list",
                ))
            }
        };
        let reply = answer_of(answer);
        let bytes = serde_json::to_vec(&reply).unwrap_or_default();
        peer_gone_frame(rightkit_sidecar::length_prefixed::write_frame_bytes(
            &mut stream,
            &bytes,
            OWNER_RUN_FRAME_MAX,
        ));
        log::peer_gone(stream.flush());
    }
}

impl Shared {
    pub(crate) fn own_computer_record(
        &self,
        wanted: &str,
        what: &str,
    ) -> Result<PairedDevice, HostError> {
        let registry = self
            .registry_store()
            .load()
            .map_err(|_| HostError::new("registry_unreadable", "the device list cannot be read"))?;
        let record = match guest_duty::find_named(&registry.devices, wanted) {
            Named::None => {
                return Err(HostError::new(
                    "unknown_device",
                    self.p.say(Say::UnknownNamedDevice),
                ));
            }
            Named::One(one) => *one,
            Named::Several => {
                return Err(HostError::new(
                    "ambiguous_device",
                    "more than one paired device has that name: use its device id",
                ));
            }
        };
        let link = HostLink {
            trust: Arc::new(RegistryTrust::new(self.p.registry_path())),
            p: self.p.clone(),
        };
        if record.is_guest() || !link.own_computer(&record.device.device_id) {
            return Err(HostError::new(
                "not_owner_device",
                format!(
                    "that device is not one of your own computers: {what} over the mesh is for your own computers only"
                ),
            ));
        }
        Ok(record)
    }

    pub(crate) fn owner_run_remote(&self, params: &Value) -> Result<Value, HostError> {
        let tool = params["tool"]
            .as_str()
            .unwrap_or(OWNER_RUN_TOOL)
            .to_string();
        let record = self.own_computer_record(str_param(params, "device")?, &tool)?;
        let device = record.device.device_id.clone();
        let op = params.get("op").and_then(Value::as_str).unwrap_or("");
        let mesh = self.p.live.mesh().ok_or_else(|| {
            HostError::retry(
                "mesh_off",
                "the device link is not running on this computer",
            )
        })?;
        let key = unhex::<32>(&record.public_key)
            .map_err(|_| HostError::new("malformed", "the device key is malformed"))?;
        let mut stream = mesh
            .open_stream(&key, self.p.names.alpn_owner_run, MESH_DIAL_WAIT)
            .map_err(|e| HostError::retry("host_unreachable", e.to_string()))?;
        stream.control().set_timeout(MESH_CALL_WAIT);
        let body = serde_json::to_vec(params).map_err(|e| HostError::params(e.to_string()))?;
        let no_answer = || HostError::retry("request_failed", self.p.say(Say::OwnerRunNoAnswer));
        let reply = link_call::exchange_frame(&mut stream, &body, OWNER_RUN_FRAME_MAX)
            .ok_or_else(no_answer)?;
        let value: Value = serde_json::from_slice(&reply).map_err(|_| no_answer())?;
        let result = link_call::read_answer(&value).map_err(HostError::from);
        let outcome = match &result {
            Ok(_) if op == "submit" => Some("requested".to_string()),
            Ok(answer) if answer["state"] == "finished" => Some("finished".to_string()),
            Ok(answer) if answer["state"] == "refused" => {
                Some(answer["code"].as_str().unwrap_or("refused").to_string())
            }
            Ok(_) if op == "withdraw" => Some("withdrawn".to_string()),
            Ok(_) => None,
            Err(e) => Some(e.code.clone()),
        };
        if let Some(outcome) = outcome {
            let mut fields = json!({
                "device": short(&device),
                "tool": tool,
                "op": op,
                "outcome": outcome,
                "id": short(params["id"].as_str().or_else(|| result.as_ref().ok().and_then(|r| r["id"].as_str())).unwrap_or("")),
            });
            if let Ok(answer) = &result
                && answer.get("exitCode").is_some()
            {
                fields["exitCode"] = answer["exitCode"].clone();
            }
            audit("owner_run.remote", fields);
        }
        result
    }

    pub(crate) fn ssh_connect(&self, params: &Value) -> Result<Value, HostError> {
        let wanted = str_param(params, "device")?;
        if params.get("port").and_then(Value::as_u64) != Some(u64::from(SSH_PORT)) {
            return Err(HostError::new(
                "port_refused",
                "only port 22 is carried: the other computer connects to its own 127.0.0.1:22",
            ));
        }
        let mesh = self.p.live.mesh().ok_or_else(|| {
            HostError::retry(
                "mesh_off",
                "the device link is not running on this computer",
            )
        })?;
        let record = self.own_computer_record(wanted, "ssh")?;
        let device = record.device.device_id.clone();
        let key = unhex::<32>(&record.public_key)
            .map_err(|_| HostError::new("malformed", "the device key is malformed"))?;
        let started = Instant::now();
        let mut stream = mesh
            .open_stream(&key, self.p.names.alpn_ssh, MESH_DIAL_WAIT)
            .map_err(|e| {
                ssh_log(
                    "connect",
                    &device,
                    "failed",
                    Some("host_unreachable"),
                    started,
                );
                HostError::retry("host_unreachable", e.to_string())
            })?;
        let answered = tcp_tunnel::read_status(&mut stream, SSH_LIMITS);
        if answered == Err(FarRefusal::NoAnswer) {
            ssh_log("connect", &device, "failed", Some("no_status"), started);
            return Err(HostError::retry(
                "request_failed",
                self.p.say(Say::SshNoAnswer),
            ));
        }
        let refused = |reason: &str, error: HostError| {
            ssh_log("connect", &device, "refused", Some(reason), started);
            error
        };
        match answered {
            Ok(()) => {}
            Err(FarRefusal::NotOwner) => {
                return Err(refused(
                    "refused_by_device",
                    HostError::new(
                        "refused_by_device",
                        "that computer does not list this one as one of its own computers, so it does not carry ssh",
                    ),
                ));
            }
            Err(FarRefusal::NoListener) => {
                return Err(refused(
                    "no_ssh_server",
                    HostError::new(
                        "no_ssh_server",
                        "nothing listens on 127.0.0.1:22 on that computer (turn on Remote Login on a Mac, the OpenSSH Server on Windows)",
                    ),
                ));
            }
            Err(FarRefusal::NoAnswer | FarRefusal::ConnectFailed) => {
                return Err(refused(
                    "connect_failed",
                    HostError::retry(
                        "connect_failed",
                        "that computer could not reach its own ssh server",
                    ),
                ));
            }
        }
        let (listener, port) = tcp_tunnel::listen_local()
            .ok_or_else(|| HostError::new("local_listen_failed", "no local port for the tunnel"))?;
        let token = rightkit_send::proto::random_hex(32);
        let session_token = token.clone();
        std::thread::Builder::new()
            .name("ssh-tunnel".to_string())
            .spawn(move || ssh_local_session(listener, session_token, stream, device, started))
            .map_err(|_| HostError::retry("local_listen_failed", "cannot start the tunnel"))?;
        Ok(json!({ "port": port, "token": token }))
    }
}

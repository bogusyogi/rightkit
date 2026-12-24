//! A computer with no screen: its shared inbox, what it takes without asking, and the files
//! taken for an agent chat.

use std::path::PathBuf;

use serde_json::json;

#[cfg(target_os = "linux")]
use crate::headless::{self, HeadlessHost, shared_inbox_sound};
use crate::headless::{HeadlessEnd, HeadlessKind};
use crate::mesh::{AgentTag, Mesh, MeshDevice, MeshHost, valid_agent_tag};
use crate::mesh_phone::is_phone;
use crate::proto::{random_hex, reserve_unique};
use crate::quota::{FolderProblem, fits_with_reserve, real_folder};
use crate::tagged::{self, Recorded};
use crate::transport::ManifestEntry;
use crate::{TrustState, lock, now_ms};
fn agent_real_folder(folder: &std::path::Path) -> Result<(), &'static str> {
    real_folder(folder).map_err(|problem| match problem {
        FolderProblem::NotAFolder => "agent_folder_not_a_folder",
        FolderProblem::Failed => "agent_folder_failed",
    })
}

#[cfg(target_os = "linux")]
struct Here<'a, H: MeshHost> {
    mesh: &'static Mesh<H>,
    from: &'a MeshDevice,
    count: usize,
    bytes: u64,
    names: &'a [(String, u64)],
    is_message: bool,
}

#[cfg(target_os = "linux")]
impl<H: MeshHost> HeadlessHost for Here<'_, H> {
    fn decide(&self) -> Option<bool> {
        self.mesh.decide(
            self.from,
            self.count,
            self.bytes,
            self.names,
            self.is_message,
        )
    }

    fn inbox_missing(&self) -> bool {
        self.mesh.split_user_host() && self.mesh.headless_inbox().is_none()
    }

    fn own_computer(&self) -> bool {
        self.mesh.device(&self.from.device_id).is_some()
            && self
                .mesh
                .link()
                .is_some_and(|l| l.own_computer(&self.from.device_id))
    }

    fn disk_ok(&self) -> bool {
        let mut base = self.mesh.plain_save_dir();
        while !base.exists() {
            if !base.pop() {
                break;
            }
        }
        self.mesh.disk_ok_in(&base, self.bytes)
    }

    fn quota_take(&self) -> Result<(), &'static str> {
        self.mesh.agent_quota_take(self.bytes)
    }
}

impl<H: MeshHost> Mesh<H> {
    #[cfg(target_os = "linux")]
    pub(crate) fn headless_inbox(&'static self) -> Option<PathBuf> {
        let path = PathBuf::from(self.rules.inbox_dir);
        shared_inbox_sound(
            &path,
            rightkit_sys::host::effective_uid(),
            self.chat_user_gid(),
        )
        .then_some(path)
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) fn headless_inbox(&'static self) -> Option<PathBuf> {
        None
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn chat_user_gid(&'static self) -> Option<u32> {
        let config: serde_json::Value =
            serde_json::from_slice(&std::fs::read(self.rules.split_user_config).ok()?).ok()?;
        let uid = config.get("chat_uid")?.as_u64()?;
        let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
        passwd.lines().find_map(|line| {
            let mut fields = line.split(':');
            let (_name, _password) = (fields.next()?, fields.next()?);
            let user: u64 = fields.next()?.parse().ok()?;
            let group: u32 = fields.next()?.parse().ok()?;
            (user == uid).then_some(group)
        })
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn split_user_host(&'static self) -> bool {
        std::fs::symlink_metadata(self.rules.split_user_config).is_ok()
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) fn split_user_host(&'static self) -> bool {
        false
    }

    pub(crate) fn plain_save_dir(&'static self) -> PathBuf {
        if self.split_user_host() {
            if let Some(inbox) = self.headless_inbox() {
                return inbox;
            }
        }
        self.host.save_dir()
    }

    pub(crate) fn in_shared_inbox(&'static self, file: &std::path::Path) -> bool {
        self.split_user_host()
            && self
                .headless_inbox()
                .is_some_and(|inbox| file.starts_with(inbox))
    }

    pub fn headless_folder(&'static self) -> Option<PathBuf> {
        if !cfg!(target_os = "linux") || (self.split_user_host() && self.headless_inbox().is_none())
        {
            return None;
        }
        Some(self.plain_save_dir())
    }

    pub(crate) fn save_inbox_text(&'static self, text: &str) -> Result<(), HeadlessEnd> {
        if !cfg!(target_os = "linux") {
            return Ok(());
        }
        let Some(inbox) = self.headless_folder() else {
            return Err((HeadlessKind::NoInbox, "headless_inbox_missing"));
        };
        std::fs::create_dir_all(&inbox)
            .map_err(|_| (HeadlessKind::NoInbox, "headless_inbox_unwritable"))?;
        if !self.disk_ok_in(&inbox, text.len() as u64) {
            return Err((HeadlessKind::NoSpace, "headless_disk_reserve"));
        }
        let name = format!("message-{}-{}.txt", now_ms(), random_hex(4));
        let path = reserve_unique(&inbox, &[name])
            .map_err(|_| (HeadlessKind::NoInbox, "headless_inbox_unwritable"))?;
        let written = std::fs::write(&path, text.as_bytes());
        #[cfg(unix)]
        let written = written.and_then(|()| {
            use std::os::unix::fs::PermissionsExt;
            let mode = if self.split_user_host() { 0o640 } else { 0o600 };
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
        });
        if written.is_err() {
            self.host
                .removed("remove_file", std::fs::remove_file(&path));
            return Err((HeadlessKind::NoInbox, "headless_inbox_unwritable"));
        }
        self.host.log(
            false,
            "share.inbox.saved",
            json!({ "bytes": text.len(), "kind": "message" }),
        );
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn decide_here(
        &'static self,
        from: &MeshDevice,
        count: usize,
        bytes: u64,
        names: &[(String, u64)],
        is_message: bool,
        agent: bool,
    ) -> Result<Option<bool>, HeadlessEnd> {
        let here = Here {
            mesh: self,
            from,
            count,
            bytes,
            names,
            is_message,
        };
        let judged = headless::decide(self.trust_of(&from.device_id), is_message, agent, &here).map_err(
            |end| {
                self.host.log(true,
                    "share.headless.ended",
                    json!({ "peer": from.device_id, "outcome": end.0.code(), "reason": end.1, "message": is_message }),
                );
                end
            },
        )?;
        if judged.auto {
            self.host.log(false,
                "share.headless.accepted",
                json!({ "peer": from.device_id, "files": count, "bytes": bytes, "message": is_message, "auto": true }),
            );
            self.host.security(
                "send.decided",
                json!({ "accepted": true, "always": false, "route": "mesh", "auto": true, "headless": true }),
            );
        }
        Ok(judged.answer)
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) fn decide_here(
        &'static self,
        from: &MeshDevice,
        count: usize,
        bytes: u64,
        names: &[(String, u64)],
        is_message: bool,
        _agent: bool,
    ) -> Result<Option<bool>, HeadlessEnd> {
        Ok(self.decide(from, count, bytes, names, is_message))
    }

    pub(crate) fn agent_dir(&'static self, chat: &str) -> Result<PathBuf, &'static str> {
        if self.split_user_host() && self.headless_inbox().is_none() {
            return Err("headless_inbox_missing");
        }
        let base = self.plain_save_dir();
        std::fs::create_dir_all(&base).map_err(|_| "agent_folder_failed")?;
        let root = base.join("agents");
        agent_real_folder(&root)?;
        let dir = root.join(tagged::folder_name(chat));
        agent_real_folder(&dir)?;
        Ok(dir)
    }

    pub(crate) fn agent_disk_ok(&'static self, bytes: u64) -> bool {
        self.disk_ok_in(&self.plain_save_dir(), bytes)
    }

    pub(crate) fn disk_ok_in(&'static self, base: &std::path::Path, bytes: u64) -> bool {
        let Some(text) = base.to_str() else {
            return false;
        };
        self.host.capacity(text).is_some_and(|(total, available)| {
            fits_with_reserve(total, available, bytes, self.rules.agent_reserve_min)
        })
    }

    pub(crate) fn agent_check(
        &'static self,
        from: &MeshDevice,
        tag: &AgentTag,
        count: usize,
        bytes: u64,
        manifest: Option<&[ManifestEntry]>,
    ) -> Result<(), &'static str> {
        tagged::check(
            &tag.chat,
            &tag.reference,
            is_phone(&from.platform),
            count,
            bytes,
            manifest,
            tagged::Limits {
                files: self.rules.agent_files_max,
                bytes: self.rules.agent_bytes_max,
            },
        )
    }

    pub(crate) fn agent_accept_dir(
        &'static self,
        tag: &AgentTag,
        bytes: u64,
    ) -> Result<PathBuf, &'static str> {
        if !self.agent_disk_ok(bytes) {
            return Err("agent_disk_reserve");
        }
        self.agent_dir(&tag.chat)
    }

    pub(crate) fn agent_auto_eligible(&'static self, from: &MeshDevice) -> bool {
        let switch_on = self.host.auto_accept_files();
        switch_on
            && self.trust_of(&from.device_id) != TrustState::Deny
            && self.device(&from.device_id).is_some()
            && self.link().is_some_and(|l| l.own_computer(&from.device_id))
    }

    pub(crate) fn agent_quota_take(&'static self, bytes: u64) -> Result<(), &'static str> {
        if lock(&self.agent_window).take(bytes) {
            Ok(())
        } else {
            Err("agent_hourly_quota")
        }
    }

    pub(crate) fn agent_accepted(&'static self, from: &MeshDevice, count: usize, bytes: u64) {
        self.host.log(
            false,
            "share.agent.accepted",
            json!({ "peer": from.device_id, "files": count, "bytes": bytes, "auto": true }),
        );
        self.host.security(
            "send.decided",
            json!({ "accepted": true, "always": false, "route": "mesh", "auto": true }),
        );
    }

    pub(crate) fn agent_refused(
        &'static self,
        from: &MeshDevice,
        reason: &'static str,
        auto: bool,
    ) {
        self.host.log(
            true,
            "share.agent.refused",
            json!({ "peer": from.device_id, "reason": reason, "auto": auto }),
        );
        if auto {
            self.host.security(
                "send.decided",
                json!({ "accepted": false, "always": false, "route": "mesh", "auto": true, "reason": reason }),
            );
        }
    }

    pub fn agent_records_dir(&'static self) -> PathBuf {
        self.host.state_dir().join(self.rules.arrivals_dir)
    }

    pub(crate) fn agent_batch_done(
        &'static self,
        tag: &AgentTag,
        device_id: &str,
        saved: &[String],
    ) {
        if !valid_agent_tag(tag) {
            return;
        }
        let outcome = tagged::record(
            &self.agent_records_dir(),
            tagged::Arrival {
                chat: &tag.chat,
                reference: &tag.reference,
                device_id,
                saved,
                at_ms: now_ms(),
            },
            self.rules.agent_record_life,
            |removed| self.host.removed("remove_file", removed),
        );
        match outcome {
            Recorded::NoFolder => {
                self.host
                    .log(true, "share.agent.record_failed", json!({ "error": "io" }))
            }
            Recorded::ReferenceTaken => self.host.log(
                true,
                "share.agent.record_failed",
                json!({ "peer": device_id, "error": "reference_taken" }),
            ),
            Recorded::Failed => self.host.log(
                true,
                "share.agent.record_failed",
                json!({ "peer": device_id, "error": "io" }),
            ),
            Recorded::Saved { bytes } => self.host.log(
                false,
                "share.agent.saved",
                json!({ "peer": device_id, "files": saved.len(), "bytes": bytes }),
            ),
        }
    }
}

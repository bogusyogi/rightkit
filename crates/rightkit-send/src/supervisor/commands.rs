use super::*;

pub(super) enum RoutePeer {
    Known(String),
    RetryOf(String),
}

impl RoutePeer {
    fn resolve<M: MeshHost>(self, mesh: &'static Mesh<M>) -> String {
        match self {
            RoutePeer::Known(peer) => peer,
            RoutePeer::RetryOf(id) => mesh.retry_peer(&id),
        }
    }
}

impl<H: ShareHost> Supervisor<H> {
    pub(super) fn drain_commands(&'static self) {
        for command in drain_json_dir(&self.state_dir().join(crate::hub_client::COMMANDS_DIR)) {
            self.apply(&command);
        }
    }

    fn route_queue(&'static self) -> &'static JobQueue<RoutePeer> {
        self.queue.get_or_init(|| {
            JobQueue::start(
                "share-route",
                32,
                QueueHooks {
                    begin: Box::new(move || self.mesh().route_job_begin()),
                    panicked: Box::new(move |peer: Option<RoutePeer>| {
                        self.host.error("share.route.panicked", json!({}));
                        if let Some(peer) = peer {
                            self.mesh().route_panicked(&peer.resolve(self.mesh()));
                        }
                    }),
                    spawn_failed: Box::new(move |name: &str, error: &str| {
                        self.host
                            .error("service.failed", json!({"thread": name, "error": error}));
                    }),
                },
            )
        })
    }

    pub(super) fn queue_route(
        &'static self,
        peer: RoutePeer,
        request: &str,
        job: impl FnOnce() + Send + 'static,
    ) {
        if let Err(refused) = self.route_queue().route(peer, job) {
            match refused {
                Refused::Full(peer) => {
                    self.refused_line(peer, Mesh::route_queue_refused);
                    self.send_failed(request, self.host.text(Text::SendQueueFull));
                }
                Refused::Disconnected(peer) => {
                    self.refused_line(peer, Mesh::route_worker_down);
                    self.send_failed(request, self.host.text(Text::SendWorkerDown));
                }
            }
        }
    }

    fn refused_line(&'static self, peer: Option<RoutePeer>, log: fn(&'static Mesh<H::Mesh>, &str)) {
        match peer {
            Some(RoutePeer::Known(peer)) => log(self.mesh(), &peer),
            Some(peer @ RoutePeer::RetryOf(_)) => {
                let mesh = self.mesh();
                mesh.host.spawn(
                    "share-route-refused",
                    Box::new(move || log(mesh, &peer.resolve(mesh))),
                );
            }
            None => log(self.mesh(), ""),
        }
    }

    fn queue_ordered(&'static self, job: impl FnOnce() + Send + 'static) {
        self.route_queue().ordered(job);
    }

    fn apply_ordered(&'static self, command: &Value) {
        let id = command["id"].as_str().unwrap_or("");
        let device = command["fingerprint"].as_str().unwrap_or("");
        match command["command"].as_str() {
            Some("cancel") => {
                if !self.mesh().cancel(id)
                    && let Some(service) = self.current_service()
                {
                    service.cancel(id);
                }
            }
            Some("dismiss") => {
                if !self.mesh().dismiss(id) {
                    self.mesh().lan_forget(id);
                    if let Some(service) = self.current_service() {
                        service.dismiss(id);
                    }
                }
            }
            Some("trust") => {
                let Some(state) = command["state"].as_str().and_then(TrustState::parse) else {
                    return;
                };
                if mesh::is_target(device) {
                    if let Err(error) = self.mesh().set_trust_checked(device, state) {
                        self.host.error(
                            "share.trust.write_failed",
                            json!({ "device": device, "error": error }),
                        );
                    }
                    self.changed();
                } else if let Some(service) = self.current_service() {
                    let _pair = self.mesh().trust().pair();
                    if service.set_trust(device, state).is_ok() {
                        self.mesh().trust().lan_trust_written(device, state);
                    } else {
                        self.mesh().trust().pair_failed(device, "lan");
                    }
                }
            }
            Some("trustForget") => {
                if mesh::is_target(device) {
                    self.mesh().trust().forget_trust(device);
                    self.changed();
                } else if let Some(service) = self.current_service() {
                    let _pair = self.mesh().trust().pair();
                    if service.forget(device).is_ok()
                        && let Err(error) = self.mesh().trust().lan_trust_forgotten(device)
                    {
                        self.mesh()
                            .host
                            .failed("share.trust_forget_failed", error.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    fn apply(&'static self, command: &Value) {
        let id = command["id"].as_str().unwrap_or("");
        let target = command["to"].as_str().unwrap_or("");
        match command["command"].as_str() {
            Some("send") if !command["agent"].is_null() => {
                let tag: Option<mesh::AgentTag> =
                    serde_json::from_value(command["agent"].clone()).ok();
                let paths = string_list(&command["paths"]);
                let target = target.to_string();
                let request = command["requestId"].as_str().unwrap_or("").to_string();
                match tag {
                    Some(tag) if mesh::is_target(&target) => {
                        let asked = request.clone();
                        self.queue_route(RoutePeer::Known(target.clone()), &asked, move || {
                            match self.mesh().send_agent(&target, paths, tag) {
                                Ok(transfer) => self.record_send_request(&request, &transfer),
                                Err(error) => {
                                    if !error.started {
                                        self.mesh().host.log(
                                            true,
                                            "share.send.refused",
                                            json!({ "peer": target, "code": error.code }),
                                        );
                                    }
                                    self.send_failed(&request, error.message)
                                }
                            }
                        });
                    }
                    _ => self.send_failed(&request, self.host.text(Text::ChatFilesPairedOnly)),
                }
                return;
            }
            Some("send") if mesh::is_target(target) => {
                let paths = string_list(&command["paths"]);
                let text = command["text"].as_str().map(str::to_string);
                let clipboard = command["clipboard"].as_bool().unwrap_or(false);
                let target = target.to_string();
                let request = command["requestId"].as_str().unwrap_or("").to_string();
                let asked = request.clone();
                self.queue_route(RoutePeer::Known(target.clone()), &asked, move || {
                    let sent = self.mesh_or_lan(&target, paths, text, clipboard);
                    match sent {
                        Ok(transfer) => self.record_send_request(&request, &transfer),
                        Err(message) => self.send_failed(&request, message),
                    }
                });
                return;
            }
            Some("accept")
                if self
                    .mesh()
                    .respond(id, true, command["always"].as_bool() == Some(true)) =>
            {
                self.audit_decision(true, command["always"].as_bool() == Some(true), "mesh");
                return;
            }
            Some("decline") if self.mesh().respond(id, false, false) => {
                self.audit_decision(false, false, "mesh");
                return;
            }
            Some("cancel") if self.mesh().cancel(id) => return,
            Some("cancel" | "dismiss" | "trust" | "trustForget") => {
                let command = command.clone();
                self.queue_ordered(move || self.apply_ordered(&command));
                return;
            }
            Some("retry") => {
                let request = command["requestId"].as_str().unwrap_or("").to_string();
                self.retry_for(id.to_string(), request);
                return;
            }
            _ => {}
        }
        let Some(service) = self.current_service() else {
            if command["command"] == "send" {
                let request = command["requestId"].as_str().unwrap_or("");
                self.send_failed(request, self.host.text(Text::NotRunning));
            }
            return;
        };
        match command["command"].as_str() {
            Some("send") => {
                let to = command["to"].as_str().unwrap_or("");
                let paths = string_list(&command["paths"]);
                let text = command["text"].as_str().map(str::to_string);
                let clipboard = command["clipboard"].as_bool().unwrap_or(false);
                let request = command["requestId"].as_str().unwrap_or("");
                match self.send_local(&service, to, paths, text, clipboard) {
                    Ok(transfer) => self.record_send_request(request, &transfer),
                    Err(message) => self.send_failed(request, message),
                }
            }
            Some("accept") => {
                let always = command["always"].as_bool() == Some(true);
                self.audit_decision(true, always, "lan");
                if always {
                    self.accept_and_allow(&service, id);
                } else {
                    service.respond(id, true);
                }
            }
            Some("decline") => {
                self.audit_decision(false, false, "lan");
                service.respond(id, false);
            }
            Some("trustLabel") => {
                if let Err(e) = service.set_label(
                    command["fingerprint"].as_str().unwrap_or(""),
                    command["label"].as_str().unwrap_or(""),
                ) {
                    self.host.error(
                        "share.trust_label.write_failed",
                        json!({ "error": self.host.error_words(&e) }),
                    );
                }
            }
            Some("trustDefault") => {
                if let Some(state) = command["state"].as_str().and_then(TrustState::parse)
                    && let Err(e) = service.set_default_state(state)
                {
                    self.host.error(
                        "share.trust_default.write_failed",
                        json!({ "error": self.host.error_words(&e) }),
                    );
                }
            }
            Some("refresh") => service.refresh(),
            _ => {}
        }
    }

    fn accept_and_allow(&self, service: &Service, id: &str) {
        let fingerprint = service
            .snapshot()
            .incoming
            .into_iter()
            .find(|incoming| incoming.id == id)
            .map(|incoming| incoming.fingerprint)
            .unwrap_or_default();
        if !fingerprint.is_empty() {
            let _pair = self.mesh().trust().pair();
            if service.set_trust(&fingerprint, TrustState::Allow).is_ok() {
                self.mesh()
                    .trust()
                    .lan_trust_written(&fingerprint, TrustState::Allow);
            } else {
                self.mesh().trust().pair_failed(&fingerprint, "lan");
            }
        }
        service.respond(id, true);
    }

    pub(super) fn send_local(
        &self,
        service: &Service,
        to: &str,
        paths: Vec<String>,
        text: Option<String>,
        clipboard: bool,
    ) -> Result<String, String> {
        let items = send_items(paths, text).ok_or_else(|| self.host.text(Text::NothingToSend))?;
        service
            .send(to, items, clipboard)
            .map_err(|e| self.host.error_words(&e))
    }
}

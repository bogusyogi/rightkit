use super::commands::RoutePeer;
use super::*;

impl<H: ShareHost> Supervisor<H> {
    pub fn state(&'static self) -> Value {
        self.state_value(false)
    }

    pub fn devices(&self) -> Value {
        serde_json::to_value(
            self.current_service()
                .map(|s| s.devices())
                .unwrap_or_default(),
        )
        .unwrap_or(Value::Null)
    }

    pub fn send(
        &'static self,
        to: String,
        paths: Vec<String>,
        text: Option<String>,
        request_id: Option<String>,
    ) -> Result<String, String> {
        let transfer = if mesh::is_target(&to) {
            self.mesh_or_lan(&to, paths, text, false)?
        } else {
            let service = self.trust_service()?;
            self.send_local(&service, &to, paths, text, false)?
        };
        self.record_send_request(request_id.as_deref().unwrap_or(""), &transfer);
        Ok(transfer)
    }

    pub(super) fn mesh_or_lan(
        &'static self,
        target: &str,
        paths: Vec<String>,
        text: Option<String>,
        clipboard: bool,
    ) -> Result<String, String> {
        match self.mesh().send(target, paths, text, clipboard) {
            Ok(id) => Ok(id),
            Err(error) => {
                if !error.started {
                    self.mesh().host.log(
                        true,
                        "share.send.refused",
                        json!({ "peer": target, "code": error.code }),
                    );
                }
                Err(error.message)
            }
        }
    }

    pub fn accept(&'static self, id: String) -> bool {
        if self.mesh().respond(&id, true, false) {
            self.audit_decision(true, false, "mesh");
            return true;
        }
        let done = self.current_service().is_some_and(|s| s.respond(&id, true));
        if done {
            self.audit_decision(true, false, "lan");
        }
        done
    }

    pub fn decline(&'static self, id: String) -> bool {
        if self.mesh().respond(&id, false, false) {
            self.audit_decision(false, false, "mesh");
            return true;
        }
        let done = self
            .current_service()
            .is_some_and(|s| s.respond(&id, false));
        if done {
            self.audit_decision(false, false, "lan");
        }
        done
    }

    pub(super) fn audit_decision(&self, accepted: bool, always: bool, route: &str) {
        self.mesh().host.security(
            "send.decided",
            json!({ "accepted": accepted, "always": always, "route": route, "auto": false }),
        );
    }

    pub fn cancel(&'static self, id: String) -> bool {
        self.mesh().cancel(&id) || self.current_service().is_some_and(|s| s.cancel(&id))
    }

    pub fn retry(&'static self, id: String) {
        self.retry_for(id, String::new());
    }

    /// [`retry`](Self::retry) whose transfer is named in `sendRequests` under `request`.
    pub(super) fn retry_for(&'static self, id: String, request: String) {
        let asked = request.clone();
        self.queue_route(RoutePeer::RetryOf(id.clone()), &asked, move || {
            match self.mesh().retry(&id) {
                Ok(transfer) => self.record_send_request(&request, &transfer),
                Err(message) => self.send_failed(&request, message),
            }
        });
    }

    /// [`retry`](Self::retry) for a caller that is told of an unknown transfer: refused with the
    /// error code, and nothing is queued.
    pub fn retry_known(&'static self, id: String) -> Result<(), &'static str> {
        self.mesh().require_known(&id)?;
        self.retry(id);
        Ok(())
    }

    pub fn dismiss(&'static self, id: String) {
        if self.mesh().dismiss(&id) {
            return;
        }
        self.mesh().lan_forget(&id);
        if let Some(service) = self.current_service() {
            service.dismiss(&id);
        }
    }

    fn trust_service(&self) -> Result<Arc<Service>, String> {
        self.current_service()
            .ok_or_else(|| self.host.text(Text::NotRunning))
    }

    fn trust_changed(&self) {
        self.changed();
        self.host
            .emit(self.mesh().rules.events.devices, Value::Null);
    }

    fn parse_state(&self, state: &str) -> Result<TrustState, String> {
        TrustState::parse(state).ok_or_else(|| self.host.text(Text::ChooseState))
    }

    pub fn trust_set(&self, fingerprint: String, state: String) -> Result<(), String> {
        if mesh::is_target(&fingerprint) {
            self.mesh()
                .set_trust_checked(&fingerprint, self.parse_state(&state)?)?;
            self.trust_changed();
            return Ok(());
        }
        let state = self.parse_state(&state)?;
        let service = self.trust_service()?;
        let _pair = self.mesh().trust().pair();
        service
            .set_trust(&fingerprint, state)
            .map_err(|e| self.host.error_words(&e))?;
        self.mesh().trust().lan_trust_written(&fingerprint, state);
        self.trust_changed();
        Ok(())
    }

    pub fn trust_label(&self, fingerprint: String, label: String) -> Result<(), String> {
        self.trust_service()?
            .set_label(&fingerprint, &label)
            .map_err(|e| self.host.error_words(&e))?;
        self.trust_changed();
        Ok(())
    }

    pub fn trust_forget(&self, fingerprint: String) -> Result<(), String> {
        if mesh::is_target(&fingerprint) {
            self.mesh().trust().forget_trust(&fingerprint);
            self.trust_changed();
            return Ok(());
        }
        let service = self.trust_service()?;
        let _pair = self.mesh().trust().pair();
        service
            .forget(&fingerprint)
            .map_err(|e| self.host.error_words(&e))?;
        self.mesh()
            .trust()
            .lan_trust_forgotten(&fingerprint)
            .map_err(|e| e.to_string())?;
        self.trust_changed();
        Ok(())
    }

    pub fn trust_default(&self, state: String) -> Result<(), String> {
        self.trust_service()?
            .set_default_state(self.parse_state(&state)?)
            .map_err(|e| self.host.error_words(&e))?;
        self.trust_changed();
        Ok(())
    }
}

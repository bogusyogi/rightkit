//! The health probe of a supervised host: a held connection asked for readiness on every poll, a
//! periodic fresh connect so a host that stopped accepting is seen, and the check that the record
//! answering belongs to the child that was launched.

use std::time::Duration;

use serde_json::json;

use crate::probe_failure::{bounded, ProbeFailure, CANARY_EVERY, CANARY_TRIP};
use crate::{Client, ClientConfig, HostExpectation, ERROR_TIMEOUT};

/// What the periodic fresh connect reported.
pub enum CanaryEvent<'a> {
    /// A fresh connect failed; `consecutive` counts the failures in a row.
    Failed {
        failure: &'a ProbeFailure,
        consecutive: u32,
    },
    /// A fresh connect succeeded after `after_failures` failures.
    Recovered { after_failures: u32 },
}

pub struct SupervisedProbe {
    config: ClientConfig,
    expect: HostExpectation,
    method: &'static str,
    timeout: Duration,
    held: Option<Client>,
    polls: u32,
    canary_failures: u32,
}

impl SupervisedProbe {
    /// `method` is the readiness call: it answers `{ "ready": bool, "reason": text }`. `timeout`
    /// bounds the connect and each call.
    pub fn new(
        config: ClientConfig,
        expect: HostExpectation,
        method: &'static str,
        timeout: Duration,
    ) -> Self {
        SupervisedProbe {
            config: config.deadline(Some(timeout)),
            expect,
            method,
            timeout,
            held: None,
            polls: 0,
            canary_failures: 0,
        }
    }

    /// One poll of the child with process id `child_pid`. A failure drops the held connection.
    pub fn check(
        &mut self,
        child_pid: u32,
        mut on_canary: impl FnMut(CanaryEvent<'_>),
    ) -> Result<(), ProbeFailure> {
        self.polls = self.polls.wrapping_add(1);
        let outcome = self.probe_once(child_pid, &mut on_canary);
        if outcome.is_err() {
            if let Some(old) = self.held.take() {
                old.abort();
            }
        }
        outcome
    }

    fn connect(&self, child_pid: u32) -> Result<Client, ProbeFailure> {
        let client = Client::connect_expecting(&self.config, &self.expect)
            .map_err(ProbeFailure::from_connect)?;
        let record = client.record().pid;
        if record != child_pid {
            client.abort();
            return Err(ProbeFailure::ForeignPid {
                record,
                child: child_pid,
            });
        }
        Ok(client)
    }

    fn probe_once(
        &mut self,
        child_pid: u32,
        on_canary: &mut impl FnMut(CanaryEvent<'_>),
    ) -> Result<(), ProbeFailure> {
        if self
            .held
            .as_ref()
            .is_some_and(|c| c.is_closed() || c.record().pid != child_pid)
        {
            if let Some(old) = self.held.take() {
                old.abort();
            }
        }
        if self.held.is_none() {
            self.held = Some(self.connect(child_pid)?);
        } else if self.polls.is_multiple_of(CANARY_EVERY) {
            match self.connect(child_pid) {
                Ok(fresh) => {
                    fresh.abort();
                    if self.canary_failures > 0 {
                        on_canary(CanaryEvent::Recovered {
                            after_failures: self.canary_failures,
                        });
                    }
                    self.canary_failures = 0;
                }
                Err(failure) => {
                    self.canary_failures = self.canary_failures.saturating_add(1);
                    on_canary(CanaryEvent::Failed {
                        failure: &failure,
                        consecutive: self.canary_failures,
                    });
                    if self.canary_failures >= CANARY_TRIP {
                        return Err(ProbeFailure::Canary(Box::new(failure)));
                    }
                }
            }
        }
        let Some(client) = self.held.as_ref() else {
            return Err(ProbeFailure::Connect {
                code: "no_client".into(),
            });
        };
        client.set_deadline(Some(self.timeout));
        match client.call(self.method, json!({})) {
            Ok(value) if value["ready"] == true => Ok(()),
            Ok(value) => Err(ProbeFailure::NotReady {
                reason: value["reason"]
                    .as_str()
                    .map_or_else(|| "not ready".to_string(), bounded),
            }),
            Err(e) if e.code == ERROR_TIMEOUT => Err(ProbeFailure::Timeout(self.method)),
            Err(e) => Err(ProbeFailure::Call { code: e.code }),
        }
    }
}

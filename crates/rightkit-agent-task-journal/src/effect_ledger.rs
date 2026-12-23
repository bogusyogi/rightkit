//! The effects of a run's tool calls: written `intended` before a call that cannot be taken back,
//! settled by its outcome, and never run again while the outcome is unknown. Which calls are
//! effects, what a read-back looks for and which refusals prove nothing happened are the host's
//! ([`EffectRules`]).

use std::path::PathBuf;

use rightkit_agent_task_contract::{
    Effect, EffectClass, EffectStart, EffectState, ObservedOutcome,
};
use rightkit_job_queue::{JobError, JobResult};
use serde_json::{json, Value};

use crate::owner_thread::{self, OwnerThread};
use crate::{effects_for_task, get_claim, get_effect, held_effects, now_ms, put_effect};

/// A read the ledger may make to see whether an attempt took effect.
pub type Read<'a> = dyn Fn(&str, Value) -> Option<Value> + 'a;

pub trait EffectRules {
    /// The class of a call that is recorded; `None` for any other call.
    fn class_of(&self, method: &str, args: &Value) -> Option<EffectClass>;
    /// What a later read-back looks for, taken before the attempt. `None`: it cannot be read back.
    fn expected(&self, method: &str, args: &Value, read: &Read<'_>) -> Option<Value>;
    fn observe(
        &self,
        want: &Value,
        since_ms: u64,
        read: &Read<'_>,
    ) -> (ObservedOutcome, Option<String>);
    /// Whether an attempt already observed as done must be looked at again before it counts.
    fn rechecked(&self, method: &str) -> bool;
    /// Whether an error code proves the call changed nothing.
    fn no_effect(&self, code: &str) -> bool;
    /// The outside id in a successful answer.
    fn outside_ref(&self, answer: &Value) -> Option<String>;
}

/// An effect written `intended` and not yet settled.
pub struct Pending {
    key: String,
}

pub struct EffectLedger<R> {
    pub thread: OwnerThread,
    /// Where the read-back expectations are kept.
    pub dir: PathBuf,
    pub rules: R,
    /// A read-back file that could not be written or removed, as `(step, error)`.
    pub warn: fn(&str, String),
    /// An outcome that could not be recorded, as `(effect key, error code)`.
    pub unrecorded: fn(&str, &str),
}

fn hex(text: &str) -> String {
    rightkit_crypto::hex_encode(&rightkit_crypto::sha256(text.as_bytes()))
}

fn digest_of(method: &str, args: &Value) -> String {
    format!("sha256:{}", hex(&format!("{method}\0{args}")))
}

fn held() -> JobError {
    JobError::new(
        "effect_held",
        "an earlier attempt of this exact action has an unknown outcome, so it is not run again; tell the owner to check the outside service",
    )
}

fn invalid(error: impl std::fmt::Display) -> JobError {
    JobError::new("effect_invalid", error.to_string())
}

impl<R: EffectRules> EffectLedger<R> {
    fn expected_path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{}.json", hex(key)))
    }

    fn keep(&self, key: &str, want: &Value) {
        let path = self.expected_path(key);
        let written = match path.parent() {
            Some(dir) => rightkit_fs::ensure_private_dir(dir)
                .map_err(|e| e.to_string())
                .and_then(|_| {
                    rightkit_fs::atomic_write_private(&path, want.to_string().as_bytes())
                        .map_err(|e| e.to_string())
                }),
            None => Err("no parent folder".to_string()),
        };
        if let Err(error) = written {
            (self.warn)("expected_write_failed", error);
        }
    }

    fn kept(&self, key: &str) -> Option<Value> {
        let text = std::fs::read_to_string(self.expected_path(key)).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn forget(&self, key: &str) {
        match std::fs::remove_file(self.expected_path(key)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                (self.warn)("expected_remove_failed", error.to_string());
            }
            _ => {}
        }
    }

    fn prior(&self, task_id: &str, digest: &str) -> JobResult<Vec<Effect>> {
        self.thread.with(|conn| {
            Ok(effects_for_task(conn, task_id)?
                .into_iter()
                .filter(|effect| effect.digest == digest)
                .collect())
        })
    }

    pub fn begin(
        &self,
        task_id: &str,
        method: &str,
        args: &Value,
        read: &Read<'_>,
    ) -> JobResult<Option<Pending>> {
        let Some(class) = self.rules.class_of(method, args) else {
            return Ok(None);
        };
        let digest = digest_of(method, args);
        let want = self.rules.expected(method, args, read);
        let pending = self.thread.with(|conn| {
            let prior: Vec<Effect> = effects_for_task(conn, task_id)?
                .into_iter()
                .filter(|effect| effect.digest == digest)
                .collect();
            if prior.iter().any(|effect| effect.state.blocks_retry()) {
                return Err(held());
            }
            let operation = match prior.len() {
                0 => format!("{method}:{}", &digest[7..23]),
                attempt => format!("{method}:{}#{attempt}", &digest[7..23]),
            };
            let generation = get_claim(conn, task_id)?.map_or(0, |claim| claim.generation);
            let started = u64::try_from(now_ms()).unwrap_or(0);
            let effect = Effect::intended(
                task_id,
                &operation,
                owner_thread::scope(),
                class,
                digest.clone(),
                EffectStart {
                    claim_generation: generation,
                    owner: None,
                    unattended: false,
                    now_ms: started,
                },
            );
            put_effect(conn, &effect, now_ms())?;
            Ok(Pending {
                key: effect.effect_key,
            })
        })?;
        if let Some(want) = want {
            self.keep(&pending.key, &want);
        }
        Ok(Some(pending))
    }

    pub fn finish(&self, pending: Option<Pending>, outcome: &JobResult<Value>) {
        let Some(pending) = pending else {
            return;
        };
        let state = match outcome {
            Ok(_) => EffectState::Done,
            Err(error) if self.rules.no_effect(&error.code) => EffectState::Failed,
            Err(_) => EffectState::Uncertain,
        };
        let outside = outcome
            .as_ref()
            .ok()
            .and_then(|answer| self.rules.outside_ref(answer));
        let written = self.thread.with(|conn| {
            let Some(mut effect) = get_effect(conn, &pending.key)? else {
                return Ok(());
            };
            let generation = effect.claim_generation;
            let at = u64::try_from(now_ms()).unwrap_or(0);
            effect
                .advance(state, generation, outside, at)
                .map_err(invalid)?;
            put_effect(conn, &effect, now_ms())?;
            Ok(())
        });
        if written.is_ok() && !state.blocks_retry() {
            self.forget(&pending.key);
        }
        if let Err(error) = written {
            (self.unrecorded)(&pending.key, &error.code);
        }
    }

    /// The outside id of an earlier attempt of this exact call that took effect, if a read-back or
    /// the record shows one. `resumed` says whether the run is a continuation of a parked one.
    pub fn reconcile(
        &self,
        task_id: &str,
        method: &str,
        args: &Value,
        resumed: impl Fn() -> bool,
        read: &Read<'_>,
    ) -> JobResult<Option<Option<String>>> {
        if self.rules.class_of(method, args).is_none() {
            return Ok(None);
        }
        let prior = self.prior(task_id, &digest_of(method, args))?;
        let mut happened = None;
        for mut effect in prior {
            if effect.state == EffectState::Done && resumed() {
                happened = Some(effect.outside_ref.clone());
                continue;
            }
            if effect.observed == Some(ObservedOutcome::Happened) {
                let still = !self.rules.rechecked(method)
                    || self.rules.expected(method, args, read).is_some_and(|want| {
                        self.rules.observe(&want, effect.created_at_ms, read).0
                            == ObservedOutcome::Happened
                    });
                if still {
                    happened = Some(effect.outside_ref.clone());
                }
                continue;
            }
            if !effect.state.blocks_retry() {
                continue;
            }
            if let Some(outside) = self.settle(&mut effect, read)? {
                happened = Some(outside);
            }
        }
        Ok(happened)
    }

    pub fn reconcile_held(&self, read: &Read<'_>) -> JobResult<()> {
        for mut effect in self.thread.with(held_effects)? {
            if effect.state == EffectState::Uncertain {
                self.settle(&mut effect, read)?;
            }
        }
        Ok(())
    }

    fn settle(&self, effect: &mut Effect, read: &Read<'_>) -> JobResult<Option<Option<String>>> {
        let Some(want) = self.kept(&effect.effect_key) else {
            return Ok(None);
        };
        let (observed, outside) = self.rules.observe(&want, effect.created_at_ms, read);
        if observed == ObservedOutcome::Unknown {
            return Ok(None);
        }
        let at = u64::try_from(now_ms()).unwrap_or(0);
        if effect.state == EffectState::Intended {
            let generation = effect.claim_generation;
            effect
                .advance(EffectState::Uncertain, generation, None, at)
                .map_err(invalid)?;
            self.thread.with(|conn| {
                put_effect(conn, effect, now_ms())?;
                Ok(())
            })?;
        }
        effect
            .reconcile(observed, outside.clone(), at)
            .map_err(invalid)?;
        self.thread.with(|conn| {
            put_effect(conn, effect, now_ms())?;
            Ok(())
        })?;
        self.forget(&effect.effect_key);
        Ok((observed == ObservedOutcome::Happened).then_some(outside))
    }

    /// Whether the task has an effect that blocks a retry; `true` when that cannot be read.
    pub fn unsettled(&self, task_id: &str) -> bool {
        self.thread
            .with(|conn| {
                Ok(effects_for_task(conn, task_id)?
                    .iter()
                    .any(|effect| effect.state.blocks_retry()))
            })
            .unwrap_or(true)
    }
}

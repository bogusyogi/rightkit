//! The fill transaction: the one order every login, code, card and identity fill follows.
//!
//! Order: lockdown, tab in front, place, page description, precheck, host answer, lockdown again and unchanged, tab in
//! front, place unchanged, answer check, page description again, place re-read after the final description, plan,
//! deliver. Nothing is delivered unless every step passed, and a refusal never delivers anything.

use std::future::Future;

use js_sys::Promise;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::future_to_promise;

use super::{call, call_async, js, read, sleep, Fail, Res};
use crate::rules::frames::{frame_changed, FillTarget};
use crate::rules::lockdown::{guard, unchanged, LockState};

/// How long an owner's approval may take, and how often the answer is asked again while it is pending.
pub(crate) const APPROVAL_WAIT_MS: f64 = 120_000.0;
pub(crate) const APPROVAL_POLL_MS: f64 = 1_000.0;

/// What the transaction needs from the app. `tab` is the tab id as the message named it.
pub(crate) trait Ports {
    type Page;
    fn now(&self) -> f64;
    async fn confirm(&self) -> Res<LockState>;
    async fn active_tab(&self, tab: &JsValue) -> Res<()>;
    async fn target(&self, tab: &JsValue) -> Res<FillTarget>;
    async fn prepare(&self, _target: &FillTarget) -> Res<()> {
        Ok(())
    }
    async fn describe(&self, tab: &JsValue, document: &str) -> Res<Self::Page>;
}

/// What one kind of fill does at each step.
pub(crate) trait Spec<Page> {
    type Answer;
    type Step;
    fn precheck(&self, page: &Page, target: &FillTarget) -> Res<()>;
    async fn ask(&self, target: &FillTarget) -> Res<Self::Answer>;
    fn check(&self, answer: &Self::Answer) -> Res<()>;
    fn plan(
        &self,
        before: &Page,
        after: &Page,
        target: &FillTarget,
        answer: &Self::Answer,
    ) -> Res<Self::Step>;
    async fn deliver(&self, target: &FillTarget, step: Self::Step) -> Res<()>;
}

/// A fresh confirmation for one operation, and the verdict on it.
pub(crate) async fn require_open<P: Ports>(ports: &P) -> Res<LockState> {
    let state = ports.confirm().await?;
    guard(&state, ports.now()).map_err(Fail::from)?;
    Ok(state)
}

/// Asks again while the owner has not answered in the app. Each wait is a new lockdown, tab and frame check.
pub(crate) async fn until_approved<P: Ports, T, F: Future<Output = Res<T>>>(
    ports: &P,
    tab: &JsValue,
    before: &FillTarget,
    ask: impl Fn() -> F,
    wait_ms: f64,
    poll_ms: f64,
) -> Res<T> {
    let deadline = ports.now() + wait_ms;
    loop {
        match ask().await {
            Err(Fail::Refused(code)) if code == "approval_pending" => {
                if ports.now() >= deadline {
                    return Err("approval_timeout".into());
                }
            }
            other => return other,
        }
        sleep(poll_ms).await;
        require_open(ports).await?;
        ports.active_tab(tab).await?;
        let again = ports.target(tab).await?;
        if let Some(changed) = frame_changed(before, &again) {
            return Err(changed.into());
        }
    }
}

pub(crate) async fn transaction<P: Ports, S: Spec<P::Page>>(
    ports: &P,
    tab: &JsValue,
    spec: &S,
) -> Res<()> {
    let first = require_open(ports).await?;
    ports.active_tab(tab).await?;
    let before = ports.target(tab).await?;
    ports.prepare(&before).await?;
    let page_before = ports.describe(tab, &before.document_id).await?;
    spec.precheck(&page_before, &before)?;
    // The host takes time from here. The agent may have started, and the page may not be the page asked about any more.
    let answer = spec.ask(&before).await?;
    let second = require_open(ports).await?;
    if !unchanged(&first, &second) {
        return Err("locked".into());
    }
    ports.active_tab(tab).await?;
    let after = ports.target(tab).await?;
    if let Some(changed) = frame_changed(&before, &after) {
        return Err(changed.into());
    }
    spec.check(&answer)?;
    let page_after = ports.describe(tab, &after.document_id).await?;
    // The write goes to the place read after the final description, and it must be the same place.
    let still = ports.target(tab).await?;
    if frame_changed(&before, &still).is_some() {
        return Err("navigated".into());
    }
    let step = spec.plan(&page_before, &page_after, &still, &answer)?;
    spec.deliver(&still, step).await
}

// ---- the same transaction over ports and steps given as JavaScript objects ----------------------------------------

struct JsPorts(JsValue);

/// A place the app reported, kept as its own object so that the plan and the write get the very one read last.
struct Placed {
    object: JsValue,
    target: FillTarget,
}

struct Objects {
    ports: JsPorts,
    spec: JsValue,
    place: std::cell::RefCell<Vec<Placed>>,
}

impl Objects {
    fn object_of(&self, target: &FillTarget) -> JsValue {
        self.place
            .borrow()
            .iter()
            .rev()
            .find(|p| p.target == *target)
            .map(|p| p.object.clone())
            .unwrap_or_else(|| js(target))
    }
}

impl Ports for Objects {
    type Page = JsValue;
    fn now(&self) -> f64 {
        call(&self.ports.0, "now", &[])
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(f64::NAN)
    }
    async fn confirm(&self) -> Res<LockState> {
        read(&call_async(&self.ports.0, "confirm", &[]).await?)
    }
    async fn active_tab(&self, tab: &JsValue) -> Res<()> {
        call_async(&self.ports.0, "activeTab", &[tab])
            .await
            .map(drop)
    }
    async fn target(&self, tab: &JsValue) -> Res<FillTarget> {
        let object = call_async(&self.ports.0, "target", &[tab]).await?;
        let target: FillTarget = read(&object)?;
        self.place.borrow_mut().push(Placed {
            object,
            target: target.clone(),
        });
        Ok(target)
    }
    async fn prepare(&self, target: &FillTarget) -> Res<()> {
        if super::get(&self.ports.0, "preparePage").is_function() {
            call_async(&self.ports.0, "preparePage", &[&self.object_of(target)]).await?;
        }
        Ok(())
    }
    async fn describe(&self, tab: &JsValue, document: &str) -> Res<JsValue> {
        call_async(&self.ports.0, "describePage", &[tab, &document.into()]).await
    }
}

impl Spec<JsValue> for Objects {
    type Answer = JsValue;
    type Step = JsValue;
    fn precheck(&self, page: &JsValue, target: &FillTarget) -> Res<()> {
        call(&self.spec, "precheck", &[page, &self.object_of(target)]).map(drop)
    }
    async fn ask(&self, target: &FillTarget) -> Res<JsValue> {
        call_async(&self.spec, "ask", &[&self.object_of(target)]).await
    }
    fn check(&self, answer: &JsValue) -> Res<()> {
        call(&self.spec, "check", &[answer]).map(drop)
    }
    fn plan(
        &self,
        before: &JsValue,
        after: &JsValue,
        target: &FillTarget,
        answer: &JsValue,
    ) -> Res<JsValue> {
        let pages = super::object(&[("before", before), ("after", after)]);
        // The last place read is the one planned for and written to.
        let last = self.place.borrow().last().map(|p| p.object.clone());
        let place = last.unwrap_or_else(|| js(target));
        call(&self.spec, "plan", &[&pages, &place, answer])
    }
    async fn deliver(&self, target: &FillTarget, step: JsValue) -> Res<()> {
        let last = self.place.borrow().last().map(|p| p.object.clone());
        let place = last.unwrap_or_else(|| js(target));
        call_async(&self.spec, "deliver", &[&place, &step])
            .await
            .map(drop)
    }
}

fn objects(ports: JsValue, spec: JsValue) -> Objects {
    Objects {
        ports: JsPorts(ports),
        spec,
        place: Default::default(),
    }
}

#[wasm_bindgen]
pub fn require_open_with(ports: JsValue) -> Promise {
    future_to_promise(async move {
        let state = require_open(&objects(ports, JsValue::NULL)).await?;
        Ok(js(&state))
    })
}

#[wasm_bindgen]
pub fn until_approved_with(
    ports: JsValue,
    tab: JsValue,
    before: JsValue,
    ask: js_sys::Function,
    wait_ms: Option<f64>,
    poll_ms: Option<f64>,
) -> Promise {
    future_to_promise(async move {
        let before: FillTarget = read(&before)?;
        let ports = objects(ports, JsValue::NULL);
        let again = || async { super::settled(ask.call0(&JsValue::NULL)?).await };
        let value = until_approved(
            &ports,
            &tab,
            &before,
            again,
            wait_ms.unwrap_or(APPROVAL_WAIT_MS),
            poll_ms.unwrap_or(APPROVAL_POLL_MS),
        )
        .await?;
        Ok(value)
    })
}

#[wasm_bindgen]
pub fn fill_transaction(ports: JsValue, tab: JsValue, spec: JsValue) -> Promise {
    future_to_promise(async move {
        let all = objects(ports, spec);
        transaction(&all, &tab, &all).await?;
        Ok(JsValue::UNDEFINED)
    })
}

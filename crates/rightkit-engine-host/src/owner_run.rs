//! Where an owner's command runs: a call that names a `device` goes to that computer over the
//! device link, and a call that names none runs on this one. The link is behind [`OwnerRunLink`],
//! so an engine built without a device link passes none.

use rightkit_job_queue::JobResult;
use serde_json::Value;

use crate::gate;

/// The device link as an owner run needs it.
pub trait OwnerRunLink {
    /// Runs on the computer `params` names.
    fn remote(&self, params: &Value) -> JobResult<Value>;
    /// This computer's name for the run, and whether a paired phone may approve it.
    fn here(&self) -> (String, bool);
}

/// Serves one owner run; `local` runs it on this computer under its name.
///
/// # Errors
///
/// `device_link_unavailable` for a call naming a device without a link, or the run's own refusal.
pub fn serve(
    link: Option<&dyn OwnerRunLink>,
    params: &Value,
    local: impl FnOnce(&Value, &str, bool) -> JobResult<Value>,
) -> JobResult<Value> {
    if params.get("device").is_some() {
        return match link {
            Some(link) => link.remote(params),
            None => Err(gate::no_device_link()),
        };
    }
    let (machine, phone) =
        link.map_or_else(|| ("this computer".to_string(), false), OwnerRunLink::here);
    local(params, &machine, phone)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Link;

    impl OwnerRunLink for Link {
        fn remote(&self, params: &Value) -> JobResult<Value> {
            Ok(json!({ "there": params["device"] }))
        }
        fn here(&self) -> (String, bool) {
            ("desk".to_string(), true)
        }
    }

    fn local(_: &Value, machine: &str, phone: bool) -> JobResult<Value> {
        Ok(json!({ "machine": machine, "phone": phone }))
    }

    #[test]
    fn a_named_device_goes_over_the_link() {
        let params = json!({ "device": "d1" });
        let reply = serve(Some(&Link), &params, local).map_err(|e| e.code);
        assert_eq!(reply, Ok(json!({ "there": "d1" })));
        let refused = serve(None, &params, local).map_err(|e| e.code);
        assert_eq!(refused, Err("device_link_unavailable".to_string()));
    }

    #[test]
    fn no_device_runs_here_under_the_links_name_for_this_computer() {
        let reply = serve(Some(&Link), &json!({}), local).map_err(|e| e.code);
        assert_eq!(reply, Ok(json!({ "machine": "desk", "phone": true })));
        let alone = serve(None, &json!({}), local).map_err(|e| e.code);
        assert_eq!(
            alone,
            Ok(json!({ "machine": "this computer", "phone": false }))
        );
    }
}

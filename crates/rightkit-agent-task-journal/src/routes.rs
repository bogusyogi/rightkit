//! Running one request over the model routes the owner allows: the primary and the fallback. Only a
//! route that is not installed or not signed in falls through to the next; any other failure ends
//! the run.

use serde_json::{json, Map, Value};

use crate::TaskError;

pub const NOT_INSTALLED_CODE: &str = "agent_not_installed";
pub const NOT_SIGNED_IN_CODE: &str = "agent_not_signed_in";
pub const UNAVAILABLE_ROUTE_CODE: &str = "route_unavailable";

/// A route the host can run: its stored id and the name shown to the owner.
#[derive(Clone, Copy, Debug)]
pub struct Route {
    pub id: &'static str,
    pub label: &'static str,
}

/// Runs `run` over `asked` (or `primary`) and then `fallback`, skipping every route that is neither
/// the primary nor the fallback. `record` takes the attempts whenever they differ from a first-time
/// answer and says whether it kept them; `unrecorded` is called when it did not.
pub fn over_routes<T>(
    routes: &[Route],
    primary: &str,
    fallback: &str,
    asked: Option<&str>,
    record: impl Fn(&Value) -> bool,
    unrecorded: impl Fn(),
    mut run: impl FnMut(&str) -> Result<T, TaskError>,
) -> Result<(T, Value), TaskError> {
    let first = asked.unwrap_or(primary);
    let allowed = |route: &str| route == primary || route == fallback;
    let mut states = Value::Object(
        routes
            .iter()
            .map(|route| {
                let state = if allowed(route.id) {
                    "ready"
                } else {
                    "not_allowed"
                };
                (route.id.to_string(), json!(state))
            })
            .collect::<Map<String, Value>>(),
    );
    let mut order = vec![first];
    if fallback != first {
        order.push(fallback);
    }
    let mut attempts: Vec<Value> = Vec::new();
    let note = |attempts: &[Value], states: &Value| {
        if !record(&json!({ "attempts": attempts, "routes": states })) {
            unrecorded();
        }
    };
    let known = order
        .into_iter()
        .filter_map(|id| routes.iter().find(|route| route.id == id))
        .map(|route| route.id);
    for route in known {
        if !allowed(route) {
            continue;
        }
        let error = match run(route) {
            Ok(done) => {
                attempts.push(json!({ "route": route, "outcome": "answered" }));
                if attempts.len() > 1 {
                    note(&attempts, &states);
                }
                let routing = json!({ "route": route, "attempts": attempts, "states": states });
                return Ok((done, routing));
            }
            Err(error) => error,
        };
        attempts.push(json!({ "route": route, "outcome": error.code }));
        let state = match error.code.as_str() {
            NOT_INSTALLED_CODE => "not_installed",
            NOT_SIGNED_IN_CODE => "not_signed_in",
            _ => {
                note(&attempts, &states);
                return Err(error);
            }
        };
        states[route] = json!(state);
    }
    note(&attempts, &states);
    let summary: Vec<String> = routes
        .iter()
        .map(|route| format!("{}: {}.", route.label, state_words(&states[route.id])))
        .collect();
    Err(TaskError::new(
        UNAVAILABLE_ROUTE_CODE,
        format!("No model route could answer. {}", summary.join(" ")),
    ))
}

fn state_words(state: &Value) -> &str {
    match state.as_str() {
        Some("not_installed") => "not installed",
        Some("not_signed_in") => "not signed in",
        Some("not_allowed") => "not switched on",
        _ => "not tried",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTES: [Route; 2] = [
        Route {
            id: "one",
            label: "One",
        },
        Route {
            id: "two",
            label: "Two",
        },
    ];

    fn missing() -> TaskError {
        TaskError::new(NOT_INSTALLED_CODE, "missing")
    }

    #[test]
    fn a_route_that_is_not_allowed_never_runs() {
        let ran = over_routes(&ROUTES, "one", "", Some("two"), |_| true, || {}, |_| Ok(()));
        let error = ran.map(|_| ()).err();
        assert_eq!(
            error.map(|e| e.message),
            Some("No model route could answer. One: not tried. Two: not switched on.".to_string())
        );
    }

    #[test]
    fn a_missing_route_falls_back() {
        let ran = over_routes(
            &ROUTES,
            "one",
            "two",
            None,
            |_| true,
            || {},
            |route| {
                if route == "one" {
                    Err(missing())
                } else {
                    Ok(route.to_string())
                }
            },
        );
        assert!(matches!(ran, Ok((answer, routing))
            if answer == "two" && routing["states"]["one"] == "not_installed"));
    }

    #[test]
    fn another_failure_does_not_fall_back() {
        let mut calls = 0;
        let ran = over_routes(
            &ROUTES,
            "one",
            "two",
            None,
            |_| true,
            || {},
            |_| {
                calls += 1;
                Err::<(), _>(TaskError::new("agent_failed", "no"))
            },
        );
        assert!(ran.is_err());
        assert_eq!(calls, 1);
    }
}

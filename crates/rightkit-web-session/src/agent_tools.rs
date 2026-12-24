//! The agent's own browser tools (`browser.start`, `browser.go`, `browser.look`, `browser.do`,
//! `browser.handoff`, `browser.stop`) over this crate's [`Browser`](crate::Browser): the gate and
//! the decisions are `rightkit-remote-gateway`'s `browser_tools`; a press that may send, buy,
//! publish or delete is asked of the owner and bound to the exact control and address.
//! [`SessionBrowser`] is the same browser as the gateway's saved-login and payment fill sees it.

use crate::{self as browser, BrowserAct, Look, SecretFillError, Shot};
use rightkit_credentials::vault_request::Destination;
use rightkit_owner_approvals::PhoneError;
use rightkit_remote_gateway::browser_tools::{
    self as policy, Control, Decision, Intent, TEXT_CHARS, WAIT_SECS, id_arg, invalid, text_arg,
};
use rightkit_remote_gateway::settings::Settings;
use rightkit_remote_gateway::{Call, Refusal, Result, agent_secrets, approvals};
use serde_json::{Value, json};
use std::time::Duration;

/// The host's words and device for the browser tools.
#[derive(Clone, Copy)]
pub struct Host {
    /// The app's name as the owner knows it.
    pub app_name: &'static str,
    /// The name the owner's approval request gives this computer.
    pub this_computer: fn() -> String,
}

const WAIT: Duration = Duration::from_secs(WAIT_SECS);

fn fail(error: PhoneError) -> Refusal {
    policy::fail(&error.code, error.message)
}

type Tool = fn(&Host, &Call, &Value) -> Result<Value>;

/// Runs `call` when it names a `browser.*` tool, the gate first; `None` for any other.
pub fn run(host: &Host, settings: &Settings, call: &Call, args: &Value) -> Option<Result<Value>> {
    let tool: Tool = match call.tool.as_str() {
        "browser.start" => |host, _, args| start(host, args),
        "browser.go" => |_, _, args| go(args),
        "browser.look" => |_, _, args| look(args),
        "browser.do" => act,
        "browser.handoff" => |_, _, args| handoff(args),
        "browser.stop" => |_, _, args| stop(args),
        _ => return None,
    };
    Some(policy::agent_gate(settings, call).and_then(|()| tool(host, call, args)))
}

fn origin_of(url: &str) -> Option<(String, Option<u16>)> {
    let rest = url.strip_prefix("https://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => Some((host.to_ascii_lowercase(), Some(port.parse().ok()?))),
        None => Some((authority.to_ascii_lowercase(), None)),
    }
}

pub fn verify_fill_target(
    page_url: &str,
    credential_site: &Destination,
    seller: Option<&Destination>,
) -> Result<()> {
    let wrong = || {
        Refusal::new(
            "wrong_site",
            "the page's real address is not the credential's site and the approved seller; nothing was typed",
        )
    };
    let (host, port) = origin_of(page_url).ok_or_else(wrong)?;
    if !credential_site.matches_origin("https", &host, port) {
        return Err(wrong());
    }
    match seller {
        Some(seller) if !seller.matches_origin("https", &host, port) => Err(wrong()),
        _ => Ok(()),
    }
}

fn check_sites(sites: &[String]) -> Result<()> {
    if sites.is_empty() || sites.len() > 8 {
        return Err(invalid(
            "sites is one to eight host names such as booking.com",
        ));
    }
    for site in sites {
        Destination::new(site, None, None)
            .map_err(|_| invalid("a site is a plain lowercase host name such as booking.com"))?;
    }
    Ok(())
}

fn start(host: &Host, args: &Value) -> Result<Value> {
    let browser = browser::global();
    if args.get("request").is_some() {
        return browser
            .wait_request(id_arg(args, "request")?, WAIT)
            .map_err(fail);
    }
    let sites: Vec<String> = args["sites"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .ok_or_else(|| invalid("sites is a list of host names such as booking.com"))?;
    check_sites(&sites)?;
    let reason = text_arg(args, "reason", 500)?;
    let device = (host.this_computer)();
    let requester = format!("{} agent", host.app_name);
    let submitted = browser
        .submit(&sites, reason, &requester, &device)
        .map_err(fail)?;
    let request = submitted["id"]
        .as_str()
        .ok_or_else(|| Refusal::new("browser_failed", "the request had no id"))?
        .to_string();
    let mut answer = browser.wait_request(&request, WAIT).map_err(fail)?;
    if answer["state"] == "waiting" {
        answer["request"] = json!(request);
        answer["note"] = json!(
            "the owner has not answered yet; call browser_start again with this request to keep waiting"
        );
    }
    Ok(answer)
}

fn go(args: &Value) -> Result<Value> {
    let mut answer = browser::global()
        .open(id_arg(args, "session")?, text_arg(args, "url", 2048)?)
        .map_err(fail)?;
    answer["untrusted"] = json!(true);
    answer["source"] = json!("web page");
    Ok(answer)
}

fn look(args: &Value) -> Result<Value> {
    let want = |key: &str| args[key].as_bool() == Some(true);
    browser::global()
        .look(
            id_arg(args, "session")?,
            Look {
                text_chars: if want("text") { TEXT_CHARS } else { 0 },
                shot: if want("screenshot") {
                    Shot::Image
                } else {
                    Shot::No
                },
            },
        )
        .map_err(fail)
}

fn handoff(args: &Value) -> Result<Value> {
    let browser = browser::global();
    let session = id_arg(args, "session")?;
    match args["op"].as_str() {
        None | Some("start") => {
            let url = match args.get("url") {
                None | Some(Value::Null) => None,
                Some(_) => Some(text_arg(args, "url", 2048)?),
            };
            browser.login_start(session, url).map_err(fail)?;
            browser.login_wait(session, WAIT).map_err(fail)
        }
        Some("wait") => browser.login_wait(session, WAIT).map_err(fail),
        Some(_) => Err(invalid("op is start or wait")),
    }
}

fn stop(args: &Value) -> Result<Value> {
    browser::global()
        .end(id_arg(args, "session")?)
        .map_err(fail)
}

fn sensitive_input(host: &Host) -> Refusal {
    Refusal::new(
        "sensitive_input",
        format!(
            "{} does not type a password, card number, bank detail or government ID for an agent; hand the page to the owner with browser_handoff and they type it in the live view",
            host.app_name
        ),
    )
}

fn act(host: &Host, call: &Call, args: &Value) -> Result<Value> {
    let browser = browser::global();
    let session = id_arg(args, "session")?;
    let act = browser::parse_act(&args["action"]).map_err(fail)?;
    if matches!(act, BrowserAct::Type { .. }) {
        return Err(invalid(
            "typing without a ref is not offered: fill a control by its ref",
        ));
    }
    let (target, url) = match act.node() {
        Some(node) => {
            let info = browser.node_of(session, node).map_err(fail)?;
            (Some(info.clone()), info.url)
        }
        None => (None, browser.address(session).map_err(fail)?),
    };
    let control = target.as_ref().map(|info| Control {
        name: &info.name,
        sensitive: info.sensitive,
    });
    // A press lands on the focus, read now. One that cannot be read is not a text field.
    let focus = match &act {
        BrowserAct::Press { .. } => browser.focus_of(session).ok(),
        _ => None,
    };
    let in_text_field = focus.as_ref().is_some_and(|f| f.in_text_field);
    let focused = focus.map(|f| f.what).unwrap_or_default();
    let intent = match (&act, &control) {
        (BrowserAct::Fill { text, .. }, Some(control)) => Intent::Fill { control, text },
        (BrowserAct::Click { .. }, Some(control)) => Intent::Click { control },
        (BrowserAct::Press { key }, _) => Intent::Press { key, in_text_field },
        _ => Intent::Other,
    };
    let decision = policy::decide(&intent, || {
        browser::url_host(&url).is_some_and(|site| agent_secrets::pay_click_cleared(&site))
    });
    if decision == Decision::SensitiveInput {
        return Err(sensitive_input(host));
    }
    let asks = decision == Decision::Ask;
    if asks {
        let host = browser::url_host(&url).unwrap_or_default();
        let (role, name) = target
            .as_ref()
            .map(|info| (info.role.clone(), info.name.clone()))
            .unwrap_or_default();
        let summary = match &act {
            BrowserAct::Press { key } => format!(
                "press {key} in the agent's browser page on {host}, with the focus on \"{focused}\": this may send, buy or publish what the focused control holds"
            ),
            _ => format!(
                "click \"{name}\" ({role}) in the agent's browser page on {host}: this may send, buy, publish or delete"
            ),
        };
        let bind = approvals::bind_of(&[
            b"browser.do",
            call.origin.as_str().as_bytes(),
            session.as_bytes(),
            url.as_bytes(),
            role.as_bytes(),
            name.as_bytes(),
            focused.as_bytes(),
            format!("{act:?}").as_bytes(),
        ]);
        match args["approval"].as_str().filter(|a| !a.is_empty()) {
            None => {
                return Err(approvals::request_act_held(
                    call.origin,
                    "browser.do",
                    &bind,
                    &summary,
                ));
            }
            Some(id) => approvals::take_act_held(call.origin, "browser.do", &bind, id)?,
        }
    }
    browser.act_ref(session, &act).map_err(fail)
}

/// This crate's browser as the gateway's `login.fill` and `payment.fill` see it.
pub struct SessionBrowser;

impl agent_secrets::AgentBrowser for SessionBrowser {
    fn address(&self, id: &str) -> std::result::Result<String, String> {
        browser::global().address(id).map_err(|error| error.message)
    }

    fn page_url(&self) -> Option<String> {
        browser::global().page_url()
    }

    fn fill_secret(
        &self,
        target: &str,
        value: &str,
        origin: &str,
        clear: bool,
    ) -> std::result::Result<(), agent_secrets::AgentBrowserFillError> {
        use agent_secrets::AgentBrowserFillError as Fill;
        browser::global()
            .fill_secret(target, value, origin, clear)
            .map_err(|error| match error {
                SecretFillError::OriginMismatch => Fill::OriginMismatch,
                SecretFillError::NotCredentialField => Fill::NotCredentialField,
                SecretFillError::Untyped(error) => Fill::Untyped {
                    code: error.code,
                    message: error.message,
                },
                SecretFillError::Other(error) => Fill::Other {
                    message: error.message,
                },
            })
    }
}

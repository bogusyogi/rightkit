//! Provider usage responses read into limit windows: Claude's `/usage` endpoint and `/usage` CLI
//! text, Codex's `wham/usage` payload, ISO-8601 times and the claims of a sign-in token.
//!
//! Everything here is pure: no file, process, network or clock access. The host passes the
//! parsed JSON ([`rightkit_launcher::json::Value`]) and `now` (unix seconds) and gets windows
//! back. A window's name is a [`WindowLabel`], never display text: the host turns it into
//! words in its own language. The one platform step, reading a printed local time in this
//! computer's zone, is a closure the host supplies to [`parse_cli_usage`].

use rightkit_launcher::json::{self, Value};

/// Most bytes of a token's claims object that are parsed.
const CLAIMS_MAX_BYTES: usize = 64 * 1024;

/// What names a window; the host maps it to text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowLabel {
    /// The 5-hour session ("Current session").
    Session,
    /// The all-models weekly ("All models").
    AllModels,
    /// A model's weekly, with the model's display name ("Fable (weekly)").
    Weekly(String),
    /// A scoped window ("Scoped").
    Scoped,
    /// A credit seat's spend limit ("Spend limit").
    Spend,
    /// Codex's credit cap ("Credits").
    Credits,
    /// A Codex window of no known length ("Longer window").
    LongerWindow,
    /// A Codex window of this many minutes ("45m limit").
    Minutes(u64),
    /// A Codex window of this many hours ("5h limit").
    Hours(u64),
    /// A Codex window of this many days ("3d limit").
    Days(u64),
    /// A Codex window of seven days ("Weekly limit").
    WeeklyLimit,
    /// A Codex window of thirty days ("Monthly limit").
    MonthlyLimit,
    /// Any other name, already readable text.
    Other(String),
}

/// The group title of Codex's Spark windows.
pub const GROUP_SPARK: &str = "Spark";
/// The group title of Codex's code-review windows.
pub const GROUP_CODE_REVIEW: &str = "Code review";

#[derive(Clone, Debug, PartialEq)]
pub struct LimitWindow {
    /// Stable id: `session`/`weekly_all`/... for Claude, `primary`/`secondary` for Codex.
    pub key: String,
    /// The model or feature a window belongs to (Codex's Spark, code review): windows of a
    /// group show together in a titled box. `None` for the account's own windows. Holds
    /// [`GROUP_SPARK`] or [`GROUP_CODE_REVIEW`].
    pub group: Option<String>,
    pub label: WindowLabel,
    /// Used share, 0..=1.
    pub fraction: f32,
    /// Unix seconds.
    pub resets_at: Option<u64>,
    /// The window's reset has passed since its reading was taken, so what it now holds is not
    /// known: no arc and no figure are drawn for it, and no alert reads it.
    pub unknown: bool,
}

/// Unused rate-limit resets on a Codex account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResetCredits {
    pub available: u32,
    /// The soonest expiry still ahead (unix seconds).
    pub next_expiry: Option<u64>,
}

/// A Codex prepaid credit balance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CreditBalance {
    Unlimited,
    /// The number as card text, no trailing zeros ("12.5").
    Amount(String),
}

// ------------------------------------------------------------------ response parsing

pub fn percent_to_fraction(percent: f64) -> f32 {
    (percent / 100.0).clamp(0.0, 1.0) as f32
}

pub fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) if text.chars().all(|c| c.is_lowercase() || !c.is_alphabetic()) => {
            first.to_uppercase().collect::<String>() + chars.as_str()
        }
        _ => text.to_string(),
    }
}

pub fn claude_label(kind: &str) -> WindowLabel {
    match kind {
        "session" => WindowLabel::Session,
        "weekly_all" => WindowLabel::AllModels,
        "weekly_opus" => WindowLabel::Weekly("Opus".to_string()),
        "weekly_sonnet" => WindowLabel::Weekly("Sonnet".to_string()),
        "weekly_scoped" | "scoped" => WindowLabel::Scoped,
        // A model's weekly says it is weekly, as the endpoint's does (#134).
        other if other.starts_with("weekly_") => {
            WindowLabel::Weekly(capitalize(&other.replace("weekly_", "").replace('_', " ")))
        }
        other => WindowLabel::Other(capitalize(&other.replace('_', " "))),
    }
}

pub fn claude_order(key: &str) -> u8 {
    match key {
        "session" => 0,
        "weekly_all" => 1,
        // Last: a balance is not one of the plan's periods (the Mac's order).
        "spend" => 3,
        _ => 2,
    }
}

/// `limits` is the forward-compatible list; the two named windows are merged in so a window
/// that has just rolled over (missing from `limits`) is not lost. A window without a reset
/// time is skipped, as on the Mac notch.
pub fn claude_windows(root: &Value) -> Vec<LimitWindow> {
    let mut windows: Vec<LimitWindow> = Vec::new();
    if let Some(items) = root.get("limits").and_then(Value::as_array) {
        for item in items {
            let Some(kind) = item.get("kind").and_then(Value::as_str) else {
                continue;
            };
            let Some(percent) = item.get("percent").and_then(Value::as_f64) else {
                continue;
            };
            let Some(resets_at) = item
                .get("resets_at")
                .and_then(Value::as_str)
                .and_then(parse_iso8601)
            else {
                continue;
            };
            let model = item
                .path(&["scope", "model", "display_name"])
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty());
            windows.push(LimitWindow {
                unknown: false,
                key: kind.to_string(),
                group: None,
                // A model's weekly names the model and says it is weekly: "Fable (weekly)" (#134).
                label: match model {
                    Some(name) if kind.starts_with("weekly") => {
                        WindowLabel::Weekly(name.to_string())
                    }
                    Some(name) => WindowLabel::Other(name.to_string()),
                    None => claude_label(kind),
                },
                fraction: percent_to_fraction(percent),
                resets_at: Some(resets_at),
            });
        }
    }
    for (member, key) in [("five_hour", "session"), ("seven_day", "weekly_all")] {
        if windows.iter().any(|w| w.key == key) {
            continue;
        }
        let Some(window) = root.get(member) else {
            continue;
        };
        let Some(utilization) = window.get("utilization").and_then(Value::as_f64) else {
            continue;
        };
        let Some(resets_at) = window
            .get("resets_at")
            .and_then(Value::as_str)
            .and_then(parse_iso8601)
        else {
            continue;
        };
        windows.push(LimitWindow {
            unknown: false,
            key: key.to_string(),
            group: None,
            label: claude_label(key),
            fraction: percent_to_fraction(utilization),
            resets_at: Some(resets_at),
        });
    }
    windows.extend(claude_spend_window(root));
    windows.sort_by_key(|w| claude_order(&w.key));
    windows
}

/// The spend limit of a credit-billed seat as one window, as the Mac draws it (its "Spend
/// limit"). Shown only where the response reports a spend block that is on and has a limit;
/// the share is used divided by limit, from the two amounts in their own currency exponent.
pub fn claude_spend_window(root: &Value) -> Option<LimitWindow> {
    let spend = root.get("spend")?;
    if spend.get("enabled").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let amount = |member: &str| -> Option<f64> {
        let block = spend.get(member)?;
        let minor = block.get("amount_minor").and_then(json_number)?;
        let exponent = block.get("exponent").and_then(json_number).unwrap_or(2.0);
        Some(minor / 10f64.powf(exponent))
    };
    let used = amount("used")?;
    let limit = amount("limit").filter(|limit| *limit > 0.0)?;
    Some(LimitWindow {
        unknown: false,
        key: "spend".to_string(),
        group: None,
        label: WindowLabel::Spend,
        fraction: (used / limit) as f32,
        resets_at: None,
    })
}

pub fn codex_label(window_seconds: f64, fallback_primary: bool) -> WindowLabel {
    if window_seconds <= 0.0 {
        return if fallback_primary {
            WindowLabel::Session
        } else {
            WindowLabel::LongerWindow
        };
    }
    let minutes = window_seconds / 60.0;
    if minutes < 60.0 {
        return WindowLabel::Minutes(minutes as u64);
    }
    if minutes < 60.0 * 24.0 {
        return WindowLabel::Hours((minutes / 60.0) as u64);
    }
    let days = (minutes / (60.0 * 24.0)).round() as u64;
    match days {
        7 => WindowLabel::WeeklyLimit,
        30 => WindowLabel::MonthlyLimit,
        other => WindowLabel::Days(other),
    }
}

/// One Codex window object as a `LimitWindow`, or `None` when it has no used share.
fn codex_window(
    window: &Value,
    key: &str,
    group: Option<&str>,
    primary: bool,
    now: u64,
) -> Option<LimitWindow> {
    let percent = window.get("used_percent").and_then(Value::as_f64)?;
    let seconds = window
        .get("limit_window_seconds")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let resets_at = window
        .get("reset_at")
        .and_then(Value::as_f64)
        .map(|at| at as u64)
        .or_else(|| {
            window
                .get("reset_after_seconds")
                .and_then(Value::as_f64)
                .map(|after| now + after as u64)
        });
    Some(LimitWindow {
        unknown: false,
        key: key.to_string(),
        group: group.map(str::to_string),
        label: codex_label(seconds, primary),
        fraction: percent_to_fraction(percent),
        resets_at,
    })
}

/// A rate-limit object's primary then secondary window under the given keys. One unreadable
/// window never drops its sibling; keys already present are not added twice.
fn push_codex_pair(
    windows: &mut Vec<LimitWindow>,
    limit: &Value,
    keys: (&str, &str),
    group: Option<&str>,
    now: u64,
) {
    for (key, member, primary) in [
        (keys.0, "primary_window", true),
        (keys.1, "secondary_window", false),
    ] {
        if windows.iter().any(|w| w.key == key) {
            continue;
        }
        if let Some(window) = limit
            .get(member)
            .and_then(|w| codex_window(w, key, group, primary, now))
        {
            windows.push(window);
        }
    }
}

fn is_spark(extra: &Value) -> bool {
    ["limit_name", "metered_feature"].iter().any(|name| {
        extra
            .get(name)
            .and_then(Value::as_str)
            .is_some_and(|text| text.to_ascii_lowercase().contains("spark"))
    })
}

/// The account's primary and secondary windows, then (as on the Mac) the Spark model's own
/// windows and code review's, each grouped under a title for the hover card.
pub fn codex_windows(root: &Value, now: u64) -> Vec<LimitWindow> {
    let mut windows = Vec::new();
    if let Some(limit) = root.get("rate_limit") {
        push_codex_pair(&mut windows, limit, ("primary", "secondary"), None, now);
    }
    if let Some(extras) = root.get("additional_rate_limits").and_then(Value::as_array) {
        for extra in extras.iter().filter(|extra| is_spark(extra)) {
            if let Some(limit) = extra.get("rate_limit") {
                let keys = ("spark", "spark-secondary");
                push_codex_pair(&mut windows, limit, keys, Some(GROUP_SPARK), now);
            }
        }
    }
    if let Some(limit) = root.get("code_review_rate_limit") {
        let keys = ("code-review", "code-review-secondary");
        push_codex_pair(&mut windows, limit, keys, Some(GROUP_CODE_REVIEW), now);
    }
    // No rolling windows at all: a credit-based (Business or Team) seat, whose spend cap is
    // the only allowance it can show.
    if windows.is_empty()
        && let Some(window) = codex_credit_cap(root)
    {
        windows.push(window);
    }
    windows
}

/// A number the backend sends either as a JSON number or as a decimal string ("374.92").
pub fn json_number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        .filter(|number| number.is_finite())
}

/// The workspace spend control's cap as one window.
pub fn codex_credit_cap(root: &Value) -> Option<LimitWindow> {
    let limit = root.path(&["spend_control", "individual_limit"])?;
    let percent = limit.get("used_percent").and_then(json_number)?;
    Some(LimitWindow {
        unknown: false,
        key: "credits".to_string(),
        group: None,
        label: WindowLabel::Credits,
        fraction: percent_to_fraction(percent),
        resets_at: limit
            .get("reset_at")
            .and_then(json_number)
            .map(|at| at as u64),
    })
}

/// The prepaid balance: unlimited, or the number when there is a balance (or the account says
/// it has credits). `None` when the payload carries none.
pub fn codex_credits(root: &Value) -> Option<CreditBalance> {
    let credits = root.get("credits")?;
    if credits.get("unlimited").and_then(Value::as_bool) == Some(true) {
        return Some(CreditBalance::Unlimited);
    }
    let balance = credits.get("balance").and_then(json_number)?;
    let has_credits = credits.get("has_credits").and_then(Value::as_bool) == Some(true);
    if balance <= 0.0 && !has_credits {
        return None;
    }
    let text = format!("{balance:.2}");
    Some(CreditBalance::Amount(
        text.trim_end_matches('0').trim_end_matches('.').to_string(),
    ))
}

/// Unused resets: `available_count` is trusted even when the `credits` list is truncated; an
/// available credit already past its expiry is not counted.
pub fn codex_resets(root: &Value, now: u64) -> ResetCredits {
    let items = root.get("credits").and_then(Value::as_array).unwrap_or(&[]);
    let expiries: Vec<Option<u64>> = items
        .iter()
        .filter(|item| item.get("status").and_then(Value::as_str) == Some("available"))
        .map(|item| {
            item.get("expires_at")
                .and_then(Value::as_str)
                .and_then(parse_iso8601)
        })
        .collect();
    let reported = root
        .get("available_count")
        .and_then(Value::as_f64)
        .map(|count| count.max(0.0) as u32);
    let expired = expiries
        .iter()
        .flatten()
        .filter(|expiry| **expiry <= now)
        .count() as u32;
    ResetCredits {
        available: reported
            .unwrap_or(expiries.len() as u32)
            .saturating_sub(expired),
        next_expiry: expiries
            .iter()
            .flatten()
            .copied()
            .filter(|expiry| *expiry > now)
            .min(),
    }
}

// ------------------------------------------------------------------ CLI usage text

/// Turns a printed local date and time into unix seconds in this computer's zone: `(year,
/// month 1..=12, day, hour 0..=23, minute)`. `None` when the zone has no such time.
pub type LocalToUnix<'a> = &'a dyn Fn(i64, u16, u16, u16, u16) -> Option<u64>;

/// The lines `/usage` leads with:
/// `Current session: 38% used · resets Sep 7 at 2:59pm (Asia/Jakarta)` and
/// `Current week (all models): 4% used · resets ...`. The prose below them is ignored.
pub fn parse_cli_usage(text: &str, now: u64, local_to_unix: LocalToUnix<'_>) -> Vec<LimitWindow> {
    let mut windows: Vec<LimitWindow> = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("Current ") else {
            continue;
        };
        let (kind, body) = if let Some(body) = rest.strip_prefix("session:") {
            ("session".to_string(), body)
        } else if let Some((name, body)) = rest
            .strip_prefix("week (")
            .and_then(|week| week.split_once("):"))
        {
            let name = name.trim().to_lowercase();
            let name = if name == "all models" {
                "all".to_string()
            } else {
                name.replace(' ', "_")
            };
            (format!("weekly_{name}"), body)
        } else {
            continue;
        };
        if windows.iter().any(|w| w.key == kind) {
            continue;
        }
        let body = body.trim_start();
        let digits: String = body.chars().take_while(char::is_ascii_digit).collect();
        let Ok(percent) = digits.parse::<f64>() else {
            continue;
        };
        let Some(after) = body[digits.len()..]
            .trim_start()
            .strip_prefix('%')
            .and_then(|a| a.trim_start().strip_prefix("used"))
        else {
            continue;
        };
        let resets_at = after
            .split_once('\u{b7}')
            .and_then(|(_, reset)| reset.trim().strip_prefix("resets"))
            .and_then(|date| cli_reset_date(date.trim(), now, local_to_unix));
        windows.push(LimitWindow {
            unknown: false,
            label: claude_label(&kind),
            key: kind,
            group: None,
            fraction: percent_to_fraction(percent),
            resets_at,
        });
    }
    windows.sort_by_key(|w| claude_order(&w.key));
    windows
}

/// `Sep 7 at 2:59pm (Asia/Jakarta)` or `Sep 7 at 3pm` as unix seconds. No year is printed:
/// the candidate nearest `now` among last, this and next year is taken. The time is read as
/// this PC's local time (the zone in brackets is the one `claude` itself ran in); `local_to_unix`
/// does that conversion.
pub fn cli_reset_date(text: &str, now: u64, local_to_unix: LocalToUnix<'_>) -> Option<u64> {
    let text = match text.rfind('(') {
        Some(open) if text.ends_with(')') => text[..open].trim(),
        _ => text.trim(),
    };
    let mut parts = text.split_whitespace();
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let name = parts.next()?;
    let month = u16::try_from(
        MONTHS
            .iter()
            .position(|month| month.eq_ignore_ascii_case(name))?,
    )
    .ok()?
        + 1;
    let day: u16 = parts.next()?.parse().ok()?;
    if parts.next()? != "at" {
        return None;
    }
    let clock = parts.next()?.to_ascii_lowercase();
    let (clock, pm) = match (clock.strip_suffix("pm"), clock.strip_suffix("am")) {
        (Some(c), _) => (c.to_string(), true),
        (_, Some(c)) => (c.to_string(), false),
        _ => return None,
    };
    let (hour, minute) = match clock.split_once(':') {
        Some((h, m)) => (h.parse::<u16>().ok()?, m.parse::<u16>().ok()?),
        None => (clock.parse::<u16>().ok()?, 0),
    };
    if !(1..=12).contains(&hour) || minute > 59 || !(1..=31).contains(&day) {
        return None;
    }
    let hour = hour % 12 + if pm { 12 } else { 0 };
    let this_year = rightkit_time::civil_from_days(i64::try_from(now / 86_400).ok()?).0;
    (this_year - 1..=this_year + 1)
        .filter_map(|year| local_to_unix(year, month, day, hour, minute))
        .min_by_key(|at| at.abs_diff(now))
}

// ------------------------------------------------------------------ time and token helpers

/// Seconds since the epoch for `YYYY-MM-DDTHH:MM:SS[.fff](Z|+hh:mm|-hh:mm)`.
pub fn parse_iso8601(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    let number = |start: usize, end: usize| -> Option<i64> { text.get(start..end)?.parse().ok() };
    let year = number(0, 4)?;
    let month = number(5, 7)?;
    let day = number(8, 10)?;
    let hour = number(11, 13)?;
    let minute = number(14, 16)?;
    let second = number(17, 19)?;
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || !matches!(bytes.get(10), Some(b'T' | b't' | b' '))
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut index = 19;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
    }
    let offset_seconds = match bytes.get(index) {
        None | Some(b'Z' | b'z') => 0,
        Some(sign @ (b'+' | b'-')) => {
            let hours = number(index + 1, index + 3)?;
            let minutes_at = if bytes.get(index + 3) == Some(&b':') {
                index + 4
            } else {
                index + 3
            };
            let minutes = number(minutes_at, minutes_at + 2)?;
            let total = hours * 3600 + minutes * 60;
            if *sign == b'-' { -total } else { total }
        }
        _ => return None,
    };
    let days = rightkit_time::days_from_civil(year, month as u32, day as u32);
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset_seconds;
    u64::try_from(seconds).ok()
}

fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    // A JWT segment is unpadded URL-safe base64 from the issuer: white space removed, then the owner's decoder.
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    rightkit_crypto::base64url_decode(&compact).ok()
}

/// The `exp` claim (seconds) of a JWT, used only as a local expiry hint; the server decides.
pub fn jwt_expiry(token: &str) -> Option<u64> {
    jwt_claims(token)?
        .get("exp")
        .and_then(Value::as_f64)
        .map(|e| e as u64)
}

/// The claims object of a JWT, unverified: identity labels and local hints only.
pub fn jwt_claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = base64url_decode(payload)?;
    json::parse(&bytes, CLAIMS_MAX_BYTES)
}

//! `publish.lookup_unknown`: reads the account's recent posts for the one a lost answer may have created
//! (#1497), for the providers whose create cannot be repeated safely (X, Mastodon, Threads, Facebook,
//! LinkedIn).
//!
//! The lookup never creates and never changes the job: a text match can be wrong, so the person records the
//! outcome with `publish.resolve_unknown`. The answer is one of:
//!
//! - `found`: exactly one post made since the job was created carries the job's text.
//! - `ambiguous`: several do, or none does but other posts were made since (a platform may rewrite text), or
//!   the listing does not reach back to the job's creation.
//! - `not_found`: the listing reaches back to the job's creation and holds no unclaimed post since then.
//! - `lookup_failed`: the posts could not be read.
//!
//! Posts another job already records are left out. Listing endpoints are the documented ones, unverified
//! against live accounts; LinkedIn's needs the `r_member_social` or `r_organization_social` scope.
use rightkit_http::{percent_encode, Method};
use serde_json::Value;

use crate::calendar_time as time;
use crate::comment;
use crate::http::{self, Reply};
use crate::machine::{self, Drive, MachineStore};
use crate::platforms::{facebook, linkedin, mastodon, threads, x};
use crate::protocol::{PublishJob, PublishLookupPost, PublishLookupUnknownOutput, Scope};
use crate::refresh;
use crate::util::not_found;
use crate::Fail;

/// Allowed difference between the host's clock and the platform's.
const CLOCK_SKEW_SECS: i64 = 600;
const X_PAGE: usize = 100;
const MASTODON_PAGE: usize = 40;
const PAGE: usize = 50;

/// One post of a listing.
struct Listed {
    id: String,
    text: String,
    permalink: Option<String>,
    at: Option<i64>,
}

fn plain(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The listing request path for the job's account.
fn listing_path(job: &PublishJob) -> Result<String, Fail> {
    if job.platform == linkedin::PLATFORM {
        let author = linkedin::owner(&job.payload, &job.remote_account)?;
        return Ok(format!(
            "{}?author={}&q=author&count={PAGE}&sortBy=CREATED",
            linkedin::POSTS_PATH,
            percent_encode(&author)
        ));
    }
    let account = job.remote_account.as_str();
    if !plain(account) {
        return Err((
            "bad_input",
            "the job's remote_account is not a plain account id".to_string(),
        ));
    }
    Ok(match job.platform.as_str() {
        x::PLATFORM => format!(
            "/2/users/{account}/tweets?max_results={X_PAGE}&exclude=retweets,replies&tweet.fields=created_at,text,entities"
        ),
        mastodon::PLATFORM => format!(
            "/api/v1/accounts/{account}/statuses?limit={MASTODON_PAGE}&exclude_replies=true&exclude_reblogs=true"
        ),
        threads::PLATFORM => {
            format!("/v1.0/{account}/threads?fields=id,permalink,text,timestamp&limit={PAGE}")
        }
        facebook::PLATFORM => format!(
            "/{}/{account}/posts?fields=id,message,permalink_url,created_time&limit={PAGE}",
            facebook::GRAPH_VERSION
        ),
        other => {
            return Err((
                "platform_unsupported",
                format!("{other} has no recent-posts lookup; use publish.reconcile"),
            ))
        }
    })
}

fn read(job: &PublishJob, d: &Drive, path: &str) -> Reply {
    let url = format!("{}{}", d.base, path);
    let token = machine::current_token(d);
    if job.platform != linkedin::PLATFORM {
        let reply = http::send(&d.client, Method::Get, &url, &token, None, None);
        return match job.platform.as_str() {
            threads::PLATFORM => threads::normalize(reply),
            facebook::PLATFORM => facebook::normalize(reply),
            _ => reply,
        };
    }
    let version = match linkedin::api_version() {
        Ok(version) => version,
        Err((_, message)) => return Reply::Invalid(message),
    };
    let [first, second] = linkedin::request_headers(version);
    let headers = [first, second, ("X-RestLi-Method", "FINDER")];
    http::send_with(
        &d.client,
        Method::Get,
        &url,
        &token,
        None,
        None,
        &http::Extra {
            headers: &headers,
            echo: &[],
        },
    )
}

/// A platform's UTC timestamp (`...Z`, `....000Z` or `...+0000`) as seconds since the epoch.
fn instant(raw: &str) -> Option<i64> {
    let head = raw.get(..19)?;
    let zone = raw
        .get(19..)?
        .trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    if !matches!(zone, "Z" | "+0000" | "+00:00") {
        return None;
    }
    time::parse_instant(&format!("{head}Z"), "post time").ok()
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The plain text of a Mastodon status' HTML `content`.
fn html_text(html: &str) -> String {
    let mut text = String::new();
    let mut tag: Option<String> = None;
    for c in html.chars() {
        match (&mut tag, c) {
            (None, '<') => tag = Some(String::new()),
            (None, c) => text.push(c),
            (Some(name), '>') => {
                if name.starts_with("br") || name == "/p" {
                    text.push('\n');
                }
                tag = None;
            }
            (Some(name), c) => name.push(c),
        }
    }
    unescape(&text)
}

/// An X post's text with its `t.co` links expanded back, and its attachment links removed.
fn x_text(item: &Value) -> String {
    let mut text = item
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let links = item
        .get("entities")
        .and_then(|entities| entities.get("urls"))
        .and_then(Value::as_array);
    for link in links.into_iter().flatten() {
        let Some(short) = link.get("url").and_then(Value::as_str) else {
            continue;
        };
        let long = if link.get("media_key").is_some() {
            Some("")
        } else {
            link.get("expanded_url").and_then(Value::as_str)
        };
        if let Some(long) = long {
            text = text.replace(short, long);
        }
    }
    unescape(&text)
}

/// The listing's posts, and whether the platform said it has older ones. `None` when the answer is not the
/// platform's listing shape, which proves nothing about what was posted.
fn parse(platform: &str, body: &Value) -> Option<(Vec<Listed>, bool)> {
    let empty: Vec<Value> = Vec::new();
    let items = match platform {
        mastodon::PLATFORM => body.as_array()?,
        linkedin::PLATFORM => body.get("elements")?.as_array()?,
        x::PLATFORM => match body.get("data") {
            Some(data) => data.as_array()?,
            None => {
                let none = body.get("meta")?.get("result_count")?.as_u64()? == 0;
                if !none {
                    return None;
                }
                &empty
            }
        },
        _ => body.get("data")?.as_array()?,
    };
    let more = match platform {
        x::PLATFORM => body
            .get("meta")
            .and_then(|meta| meta.get("next_token"))
            .is_some(),
        mastodon::PLATFORM => items.len() >= MASTODON_PAGE,
        linkedin::PLATFORM => items.len() >= PAGE,
        _ => body
            .get("paging")
            .and_then(|paging| paging.get("next"))
            .is_some(),
    };
    let field = |item: &Value, name: &str| item.get(name).and_then(Value::as_str).map(String::from);
    let mut posts = Vec::with_capacity(items.len());
    for item in items {
        let id = field(item, "id")?;
        let (text, permalink, at) = match platform {
            x::PLATFORM => (
                x_text(item),
                Some(format!("https://x.com/i/web/status/{id}")),
                field(item, "created_at").and_then(|raw| instant(&raw)),
            ),
            mastodon::PLATFORM => (
                html_text(&field(item, "content").unwrap_or_default()),
                field(item, "url"),
                field(item, "created_at").and_then(|raw| instant(&raw)),
            ),
            threads::PLATFORM => (
                field(item, "text").unwrap_or_default(),
                field(item, "permalink"),
                field(item, "timestamp").and_then(|raw| instant(&raw)),
            ),
            facebook::PLATFORM => (
                field(item, "message").unwrap_or_default(),
                field(item, "permalink_url"),
                field(item, "created_time").and_then(|raw| instant(&raw)),
            ),
            _ => (
                field(item, "commentary").unwrap_or_default(),
                Some(format!("https://www.linkedin.com/feed/update/{id}/")),
                item.get("createdAt")
                    .and_then(Value::as_i64)
                    .map(|millis| millis / 1_000),
            ),
        };
        posts.push(Listed {
            id,
            text,
            permalink,
            at,
        });
    }
    Some((posts, more))
}

/// The text the job sends: Mastodon appends `settings.link` to the caption.
fn sent_text(job: &PublishJob) -> Result<String, Fail> {
    if job.platform == mastodon::PLATFORM {
        let body = mastodon::prepare(&job.payload)?.body(&[]);
        if let Some(status) = body.get("status").and_then(Value::as_str) {
            return Ok(status.to_string());
        }
    }
    Ok(job.payload.caption.clone())
}

fn answer(
    job: PublishJob,
    verdict: &str,
    posts: Vec<PublishLookupPost>,
    detail: String,
    calls: i64,
) -> PublishLookupUnknownOutput {
    PublishLookupUnknownOutput {
        job,
        verdict: verdict.to_string(),
        posts,
        detail,
        calls,
    }
}

/// `publish.lookup_unknown`: see the module comment. A 401 is refreshed once where a refresh grant exists.
///
/// Refused by [`PublishJobStore::require_role`](crate::jobs::PublishJobStore::require_role) before anything
/// else: the refresh can rotate the account's refresh token.
pub fn lookup_unknown(
    store: &dyn MachineStore,
    scope: &Scope,
    job_id: &str,
    d: &Drive,
) -> Result<PublishLookupUnknownOutput, Fail> {
    store.require_role()?;
    let job = store
        .load_job(scope, job_id)?
        .ok_or_else(|| not_found(job_id))?;
    if job.state != "outcome_unknown" {
        return Err((
            "invalid_transition",
            format!(
                "job {} is {}: only an outcome_unknown job is looked up",
                job.job_id, job.state
            ),
        ));
    }
    if job.phase == comment::PHASE || job.phase == "create_container" {
        return Err((
            "invalid_transition",
            format!(
                "job {} is unsure at {}, which made no post: use publish.reconcile",
                job.job_id, job.phase
            ),
        ));
    }
    let path = listing_path(&job)?;
    let want = machine::fingerprint(&sent_text(&job)?);
    let since = time::parse_instant(&job.created_at, "created_at")? - CLOCK_SKEW_SECS;

    let mut reply = read(&job, d, &path);
    let mut calls = 1;
    if matches!(reply, Reply::Unauthorized) && refresh::supports(&job.platform) {
        let (renewed, made) = refresh::refresh(&job.platform, d);
        calls += made;
        if renewed {
            reply = read(&job, d, &path);
            calls += 1;
        }
    }
    machine::record_reconcile_limit(store, &job, d, &reply)?;
    let listing = match &reply {
        Reply::Ok(body) => parse(&job.platform, body)
            .ok_or_else(|| "the answer is not a list of posts".to_string()),
        other => Err(machine::describe(other)),
    };
    let (posts, more) = match listing {
        Ok(listing) => listing,
        Err(why) => {
            let detail = format!("the recent posts could not be read ({why})");
            return Ok(answer(job, "lookup_failed", Vec::new(), detail, calls));
        }
    };

    let covered = !more
        || posts
            .iter()
            .any(|post| post.at.is_some_and(|at| at < since));
    let claimed = machine::claimed_posts(store, &job)?;
    let recent: Vec<PublishLookupPost> = posts
        .into_iter()
        .filter(|post| post.at.is_none_or(|at| at >= since) && !claimed.contains(&post.id))
        .map(|post| PublishLookupPost {
            text_matches: !want.is_empty() && machine::fingerprint(&post.text) == want,
            remote_id: post.id,
            permalink: post.permalink,
            created_at: post.at.map(time::format_instant),
        })
        .collect();
    let matching = recent.iter().filter(|post| post.text_matches).count();
    let (verdict, shown, detail) = if matching == 1 && covered {
        (
            "found",
            recent
                .into_iter()
                .filter(|post| post.text_matches)
                .collect(),
            "one post made since the job was created carries its text".to_string(),
        )
    } else if recent.is_empty() && covered {
        (
            "not_found",
            recent,
            "no unclaimed post was made on the account since the job was created".to_string(),
        )
    } else {
        let detail = if covered {
            format!(
                "{} posts were made since the job was created and {matching} carry its text; check them by hand",
                recent.len()
            )
        } else {
            "the listing does not reach back to the job's creation; check the platform by hand"
                .to_string()
        };
        ("ambiguous", recent, detail)
    };
    Ok(answer(job, verdict, shown, detail, calls))
}

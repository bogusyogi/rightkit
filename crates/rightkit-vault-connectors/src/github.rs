//! The GitHub connector: `pr.list`, `pr.read`, `pr.create` on `api.github.com`.
//!
//! Owner and repository are `Slug`s, the pull request number a `Number`; nothing else reaches the
//! path. Responses keep a short allow-list of scalar fields. The pull request body text and every
//! `*_url` that is not the public `html_url` are not in it.

use std::sync::Arc;

use crate::action::{ActionSpec, AuthHeader, HttpMethod, ResponseShape};
use crate::connector::SpecConnector;
use crate::error::ConnectorError;
use crate::params::{ParamKind, ParamSpec, Place};
use crate::transport::Transport;

pub const ID: &str = "github";
pub const HOST: &str = "api.github.com";

fn fields(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn fixed_headers() -> std::collections::BTreeMap<String, String> {
    let mut h = std::collections::BTreeMap::new();
    h.insert(
        "Accept".to_string(),
        "application/vnd.github+json".to_string(),
    );
    h.insert("X-GitHub-Api-Version".to_string(), "2022-11-28".to_string());
    h
}

fn repo_params() -> Vec<ParamSpec> {
    vec![
        ParamSpec::new("owner", Place::Path, ParamKind::Slug),
        ParamSpec::new("repo", Place::Path, ParamKind::Slug),
    ]
}

/// The three actions, validated by `SpecConnector::new`.
pub fn actions() -> Vec<ActionSpec> {
    let list_fields = fields(&[
        "number",
        "title",
        "state",
        "draft",
        "html_url",
        "created_at",
        "updated_at",
        "merged_at",
        "user.login",
        "head.ref",
        "base.ref",
    ]);

    let mut list_params = repo_params();
    list_params.push(
        ParamSpec::new(
            "state",
            Place::Query,
            ParamKind::Enum {
                values: fields(&["open", "closed", "all"]),
            },
        )
        .optional(Some("open")),
    );
    list_params.push(
        ParamSpec::new("per_page", Place::Query, ParamKind::Limit { max: 50 }).optional(Some("30")),
    );
    list_params
        .push(ParamSpec::new("page", Place::Query, ParamKind::Limit { max: 100 }).optional(None));

    let mut read_params = repo_params();
    read_params.push(ParamSpec::new("number", Place::Path, ParamKind::Number));

    let mut create_params = repo_params();
    create_params.push(ParamSpec::new(
        "title",
        Place::Body,
        ParamKind::Text { max: 256 },
    ));
    create_params.push(ParamSpec::new("head", Place::Body, ParamKind::Ref));
    create_params.push(ParamSpec::new("base", Place::Body, ParamKind::Ref));
    create_params.push(
        ParamSpec::new("body", Place::Body, ParamKind::Multiline { max: 16384 }).optional(None),
    );
    create_params.push(ParamSpec::new("draft", Place::Body, ParamKind::Bool).optional(None));

    let base = |name: &str,
                method: HttpMethod,
                path: &str,
                params: Vec<ParamSpec>,
                shape: ResponseShape| {
        ActionSpec {
            name: name.to_string(),
            host: HOST.to_string(),
            method,
            path: path.to_string(),
            params,
            headers: fixed_headers(),
            auth: AuthHeader::bearer(),
            response: shape,
            owner_confirms_each_use: false,
            max_response_bytes: 256 * 1024,
            timeout_secs: 15,
        }
    };

    vec![
        base(
            "pr.list",
            HttpMethod::Get,
            "/repos/{owner}/{repo}/pulls",
            list_params,
            ResponseShape {
                list: true,
                items_path: None,
                fields: list_fields,
                top_fields: Vec::new(),
                max_items: 50,
            },
        ),
        base(
            "pr.read",
            HttpMethod::Get,
            "/repos/{owner}/{repo}/pulls/{number}",
            read_params,
            ResponseShape {
                list: false,
                items_path: None,
                fields: fields(&[
                    "number",
                    "title",
                    "state",
                    "draft",
                    "merged",
                    "mergeable",
                    "html_url",
                    "created_at",
                    "updated_at",
                    "user.login",
                    "head.ref",
                    "base.ref",
                    "commits",
                    "additions",
                    "deletions",
                    "changed_files",
                ]),
                top_fields: Vec::new(),
                max_items: 1,
            },
        ),
        // It publishes the agent's own text under the owner's name, so the owner sees and confirms each one.
        ActionSpec {
            owner_confirms_each_use: true,
            ..base(
                "pr.create",
                HttpMethod::Post,
                "/repos/{owner}/{repo}/pulls",
                create_params,
                ResponseShape {
                    list: false,
                    items_path: None,
                    fields: fields(&[
                        "number", "title", "state", "draft", "html_url", "head.ref", "base.ref",
                    ]),
                    top_fields: Vec::new(),
                    max_items: 1,
                },
            )
        },
    ]
}

/// The GitHub connector over `transport`.
pub fn connector(transport: Arc<dyn Transport>) -> Result<SpecConnector, ConnectorError> {
    SpecConnector::new(ID, actions(), transport)
}

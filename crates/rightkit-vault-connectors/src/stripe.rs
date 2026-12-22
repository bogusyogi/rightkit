//! The business API read connector: Stripe `invoice.list` on `api.stripe.com`, read-only.
//!
//! Only invoice summary scalars survive. `hosted_invoice_url` and `invoice_pdf` are left out on
//! purpose: those links open the invoice to whoever holds them. Customer is kept as an identifier
//! only (an expanded customer object is dropped).

use std::sync::Arc;

use crate::action::{ActionSpec, AuthHeader, HttpMethod, ResponseShape};
use crate::connector::SpecConnector;
use crate::error::ConnectorError;
use crate::params::{ParamKind, ParamSpec, Place};
use crate::transport::Transport;

pub const ID: &str = "stripe";
pub const HOST: &str = "api.stripe.com";

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

pub fn actions() -> Vec<ActionSpec> {
    vec![ActionSpec {
        name: "invoice.list".to_string(),
        host: HOST.to_string(),
        method: HttpMethod::Get,
        path: "/v1/invoices".to_string(),
        params: vec![
            ParamSpec::new("limit", Place::Query, ParamKind::Limit { max: 100 })
                .optional(Some("10")),
            ParamSpec::new(
                "status",
                Place::Query,
                ParamKind::Enum {
                    values: words(&["draft", "open", "paid", "uncollectible", "void"]),
                },
            )
            .optional(None),
            ParamSpec::new("customer", Place::Query, ParamKind::Token).optional(None),
            ParamSpec::new("starting_after", Place::Query, ParamKind::Token).optional(None),
        ],
        headers: std::collections::BTreeMap::new(),
        auth: AuthHeader::bearer(),
        response: ResponseShape {
            list: true,
            items_path: Some("data".to_string()),
            fields: words(&[
                "id",
                "number",
                "status",
                "currency",
                "amount_due",
                "amount_paid",
                "amount_remaining",
                "total",
                "created",
                "due_date",
                "paid",
                "customer",
            ]),
            top_fields: words(&["has_more"]),
            max_items: 100,
        },
        owner_confirms_each_use: false,
        max_response_bytes: 512 * 1024,
        timeout_secs: 15,
    }]
}

/// The Stripe connector over `transport`.
pub fn connector(transport: Arc<dyn Transport>) -> Result<SpecConnector, ConnectorError> {
    SpecConnector::new(ID, actions(), transport)
}

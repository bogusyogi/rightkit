use rightkit_qa::step_plugin::{
    mcp, mcp_request, os_read, under, Link, McpRequest, Params, Product,
};
use serde_json::{json, Value};
use std::path::Path;

const APP: Product = Product {
    name: "Sample",
    vendor: "Vendor",
    data_root: "sample_home",
    plugin: "sample-steps",
    version: "0.0.0",
    process: "sample",
    qa: "sample-qa",
    bundle_prefix: "dev.sample",
    helper_label: "dev.sample.helper",
    window_class: "SampleSurface",
    event_log: "events.log",
};

fn params(value: Value) -> Params {
    value.as_object().cloned().unwrap_or_default()
}

fn read(value: Value) -> Result<Value, String> {
    os_read(&APP, &mut Link::stdio(), &params(value))
}

#[test]
fn a_relative_path_never_leaves_its_root() {
    let base = Path::new("base");
    assert_eq!(under(base, "a/b"), Ok(base.join("a/b")));
    assert!(under(base, "../a").is_err());
    assert!(under(base, "a/../../b").is_err());
    assert!(under(base, "\\a").is_err());
    assert!(under(base, "a\\..\\b").is_err());
}

#[test]
fn only_the_named_roots_exist() {
    let refused = APP.root_dir("elsewhere").unwrap_err();
    assert_eq!(
        refused,
        "`root` must be sample_home or install, got `elsewhere`"
    );
}

#[test]
fn calc_gives_bounds_bands_and_counts() {
    let answer = read(
        json!({"what": "calc", "value": "50%", "minus": 5, "plus": 10,
        "watch": 40, "critical": 80}),
    )
    .unwrap();
    assert_eq!(answer["low"], json!(45.0));
    assert_eq!(answer["high"], json!(60.0));
    assert_eq!(answer["band"], json!("orange"));
    let counted = read(
        json!({"what": "calc", "items": "[{\"s\":1},{\"s\":2}]", "field": "s",
        "equals": "2"}),
    )
    .unwrap();
    assert_eq!(counted["count"], json!(1));
    assert!(read(json!({"what": "calc"})).is_err());
    assert!(read(json!({"what": "launch"})).is_err());
}

#[test]
fn an_mcp_step_takes_a_method_or_a_raw_line() {
    let line = params(json!({"line": "42"}));
    assert_eq!(mcp_request(&line), Ok(McpRequest::Line("42")));
    let method = params(json!({"method": "tools/list"}));
    assert_eq!(mcp_request(&method), Ok(McpRequest::Method("tools/list")));
    for refused in [json!({}), json!({"method": "tools/list", "line": "42"})] {
        let p = params(refused);
        assert!(mcp(&APP, &mut Link::stdio(), Path::new("gateway"), &p).is_err());
    }
}

//! Behavioral regression tests for `rightkit-connector-gen`.

use rightkit_connector_gen::{
    make, n8n, rpc_path, zapier, Contract, GenError, Operation, Param, ParamType,
};

fn sample_contract() -> Contract {
    Contract {
        engine: "post-right".into(),
        version: "1.2.3".into(),
        operations: vec![
            Operation {
                method: "job.submit".into(),
                summary: "Submit a \"job\"\nline2\u{2028}sep".into(),
                params: vec![
                    Param {
                        name: "title".into(),
                        ty: ParamType::String,
                        required: true,
                        description: "Post title".into(),
                    },
                    Param {
                        name: "priority".into(),
                        ty: ParamType::Number,
                        required: false,
                        description: "Queue priority".into(),
                    },
                    Param {
                        name: "draft".into(),
                        ty: ParamType::Boolean,
                        required: false,
                        description: "Save as draft".into(),
                    },
                    Param {
                        name: "payload".into(),
                        ty: ParamType::Json,
                        required: true,
                        description: "Arbitrary JSON".into(),
                    },
                ],
            },
            Operation {
                method: "job_status-get".into(),
                summary: "Fetch status".into(),
                params: vec![Param {
                    name: "title".into(), // Same param name on a different operation is valid.
                    ty: ParamType::String,
                    required: false,
                    description: "Optional filter".into(),
                }],
            },
        ],
    }
}

#[test]
fn contract_validation_enforces_engine_method_and_param_invariants() {
    assert!(sample_contract().validate().is_ok());

    // Bad engine name (no alphanumeric chars).
    let mut c = sample_contract();
    c.engine = "---".into();
    assert_eq!(c.validate(), Err(GenError::BadEngineName));
    assert_eq!(n8n::render(&c), Err(GenError::BadEngineName));
    assert_eq!(zapier::render(&c), Err(GenError::BadEngineName));
    assert_eq!(make::render(&c), Err(GenError::BadEngineName));

    // Empty or illegal method name.
    for bad in ["", "job/submit", "job submit", "job?x=1"] {
        let mut c = sample_contract();
        c.operations[0].method = bad.into();
        assert_eq!(c.validate(), Err(GenError::BadMethodName(bad.into())));
    }

    // Duplicate method name.
    let mut c = sample_contract();
    c.operations[1].method = "job.submit".into();
    assert_eq!(
        c.validate(),
        Err(GenError::DuplicateMethod("job.submit".into()))
    );

    // Empty parameter name.
    let mut c = sample_contract();
    c.operations[0].params[0].name = String::new();
    assert_eq!(c.validate(), Err(GenError::BadParamName(String::new())));

    // Duplicate parameter name within the same operation.
    let mut c = sample_contract();
    c.operations[0].params[1].name = "title".into();
    assert_eq!(c.validate(), Err(GenError::BadParamName("title".into())));
}

#[test]
fn naming_helpers_and_rpc_path_are_normalized() {
    let c = Contract {
        engine: "  post__right!! 2  ".into(),
        version: "0.1.0".into(),
        operations: Vec::new(),
    };
    assert_eq!(c.pascal_name(), "PostRight2");
    assert_eq!(c.slug(), "post-right-2");
    assert_eq!(rpc_path("job.submit"), "/rpc/job.submit");
}

#[test]
fn n8n_zapier_and_make_render_all_param_types_auth_and_js_line_separators() {
    let contract = sample_contract();

    // n8n
    let n8n_files = n8n::render(&contract).expect("n8n render");
    let n8n_paths: Vec<&str> = n8n_files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        n8n_paths,
        vec![
            "package.json",
            "tsconfig.json",
            "credentials/PostRightApi.credentials.ts",
            "nodes/PostRight/PostRight.node.ts",
        ]
    );
    let node_ts = &n8n_files[3].contents;
    assert!(node_ts.contains("export class PostRight implements INodeType"));
    assert!(node_ts.contains("url: \"/rpc/job.submit\""));
    assert!(node_ts.contains("type: 'string'"));
    assert!(node_ts.contains("type: 'number'"));
    assert!(node_ts.contains("type: 'boolean'"));
    assert!(node_ts.contains("type: 'json'"));
    // U+2028 must be escaped so generated JS/TS never breaks on a line separator.
    assert!(node_ts.contains("\\u2028"));
    assert!(!node_ts.contains('\u{2028}'));
    assert!(n8n_files[0]
        .contents
        .contains("\"name\": \"n8n-nodes-post-right\""));
    assert!(n8n_files[2]
        .contents
        .contains("Authorization: '=Bearer {{$credentials.token}}'"));

    // Zapier
    let zapier_files = zapier::render(&contract).expect("zapier render");
    assert_eq!(zapier_files.len(), 2);
    assert_eq!(zapier_files[0].path, "package.json");
    assert_eq!(zapier_files[1].path, "index.js");
    assert!(zapier_files[0]
        .contents
        .contains("\"name\": \"post-right-zapier\""));
    let index_js = &zapier_files[1].contents;
    assert!(index_js.contains("[\"job_submit\"]: {"));
    assert!(index_js.contains("bundle.authData.baseUrl + \"/rpc/job.submit\""));
    assert!(index_js.contains("[\"payload\", \"json\"]"));
    assert!(index_js.contains("Authorization = 'Bearer ' + bundle.authData.token"));
    assert!(index_js.contains("\\u2028"));
    assert!(!index_js.contains('\u{2028}'));

    // Make
    let make_files = make::render(&contract).expect("make render");
    assert_eq!(make_files.len(), 1);
    assert_eq!(make_files[0].path, "make-app.json");
    let make_json = &make_files[0].contents;
    assert!(make_json.contains("\"name\": \"post-right\""));
    assert!(make_json.contains("\"name\": \"jobSubmit\""));
    assert!(make_json.contains("\"url\": \"/rpc/job.submit\""));
    assert!(make_json.contains("\"Authorization\": \"Bearer {{connection.token}}\""));
    assert!(make_json.contains("\\u2028"));
    assert!(!make_json.contains('\u{2028}'));
}

#[test]
fn empty_operations_contract_renders_cleanly_for_all_platforms() {
    let empty = Contract {
        engine: "EmptyApp".into(),
        version: "0.0.1".into(),
        operations: Vec::new(),
    };
    let n8n_files = n8n::render(&empty).expect("empty n8n");
    assert!(n8n_files[3]
        .contents
        .contains("// The contract lists no operations."));
    assert!(zapier::render(&empty).is_ok());
    assert!(make::render(&empty).is_ok());
}

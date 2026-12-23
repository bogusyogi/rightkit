// Tests of `--output-schema` loading, validation and the steering fragment.

use std::io::Write;

// -- 4. load_output_schema: fail-fast on missing file -----------------
#[test]
fn load_output_schema_errors_on_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("does_not_exist.schema.json");
    let result = load_output_schema(missing.to_str().unwrap());
    let err = result.expect_err("missing file should be a load error");
    assert!(
        err.contains("cannot read --output-schema file"),
        "error should mention the read failure, got: {err}"
    );
}

// -- 5. load_output_schema: fail-fast on unparseable schema JSON ------
#[test]
fn load_output_schema_errors_on_malformed_json() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("malformed.schema.json");
    {
        let mut f = std::fs::File::create(&path).expect("file should be creatable");
        f.write_all(b"{ this is not json")
            .expect("file should be writable");
    }
    let result = load_output_schema(path.to_str().unwrap());
    let err = result.expect_err("malformed JSON should be rejected");
    assert!(
        err.contains("is not valid JSON"),
        "error should call out the JSON parse failure, got: {err}"
    );
}

// -- 6. load_output_schema: rejects non-schema JSON -------------------
#[test]
fn load_output_schema_rejects_value_that_is_not_a_schema() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("not_a_schema.json");
    {
        let mut f = std::fs::File::create(&path).expect("file should be creatable");
        f.write_all(br#"{"minLength": "not-a-number-or-valid-keyword"}"#)
            .expect("file should be writable");
    }
    let err = load_output_schema(path.to_str().unwrap())
        .expect_err("a document that is not a JSON Schema must be rejected");
    assert!(err.contains("not a valid JSON Schema"), "got: {err}");
}

// -- 7. happy path: load_output_schema + validate_output_response -----
#[test]
fn load_and_validate_end_to_end_passes_for_compliant_response() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ok.schema.json");
    {
        let mut f = std::fs::File::create(&path).expect("file should be creatable");
        f.write_all(
            br#"{
                "type": "object",
                "required": ["answer"],
                "properties": {"answer": {"type": "string"}}
            }"#,
        )
        .expect("file should be writable");
    }
    let schema =
        load_output_schema(path.to_str().unwrap()).expect("well-formed schema should load");
    let response = serde_json::to_string(&serde_json::json!({"answer": "hello"}))
        .expect("response should serialize");
    parse_validated_output(&schema, &response).expect("compliant response should validate");
}

// -- 8. validate_output_response: non-JSON response is rejected --------
#[test]
fn validate_output_response_rejects_non_json_text() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ok2.schema.json");
    {
        let mut f = std::fs::File::create(&path).expect("file should be creatable");
        f.write_all(br#"{"type": "object"}"#)
            .expect("file should be writable");
    }
    let schema =
        load_output_schema(path.to_str().unwrap()).expect("well-formed schema should load");
    let err = parse_validated_output(&schema, "this is not json")
        .expect_err("non-JSON response must be rejected");
    assert!(
        err.contains("not valid JSON"),
        "error should mention JSON parse failure, got: {err}"
    );
}

// -- 9. validate_output_response: schema-violation surfaces the path ---
#[test]
fn validate_output_response_surfaces_constraint_violation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("strict.schema.json");
    {
        let mut f = std::fs::File::create(&path).expect("file should be creatable");
        f.write_all(
            br#"{
                "type": "object",
                "required": ["answer"],
                "properties": {"answer": {"type": "string"}}
            }"#,
        )
        .expect("file should be writable");
    }
    let schema =
        load_output_schema(path.to_str().unwrap()).expect("well-formed schema should load");
    let response =
        serde_json::to_string(&serde_json::json!({})).expect("empty object should serialize");
    let err = parse_validated_output(&schema, &response)
        .expect_err("missing required field should fail validation");
    assert!(
        err.contains("failed --output-schema validation"),
        "error should clearly call out schema validation failure, got: {err}"
    );
}

// -- 10. schema_steering_append: prompt fragment includes the schema ---
#[test]
fn schema_steering_append_embeds_schema_and_path() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("steer.schema.json");
    {
        let mut f = std::fs::File::create(&path).expect("file should be creatable");
        f.write_all(br#"{"type":"object","required":["x"],"properties":{"x":{"type":"string"}}}"#)
            .expect("file should be writable");
    }
    let schema =
        load_output_schema(path.to_str().unwrap()).expect("well-formed schema should load");
    let steering = schema_steering_append(&schema);
    assert!(
        steering.contains("JSON Schema"),
        "steering fragment should mention JSON Schema, got: {steering}"
    );
    assert!(
        steering.contains("steer.schema.json"),
        "steering fragment should include the source path, got: {steering}"
    );
    assert!(
        steering.contains("\"required\"") && steering.contains("\"x\""),
        "steering fragment should embed the schema body, got: {steering}"
    );
}

// -- 11. normalize_output_response: stdout is one canonical JSON document
#[test]
fn normalize_output_response_returns_canonical_json() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("canonical.schema.json");
    {
        let mut f = std::fs::File::create(&path).expect("file should be creatable");
        f.write_all(
            br#"{
                "type": "object",
                "required": ["answer"],
                "properties": {"answer": {"type": "string"}}
            }"#,
        )
        .expect("file should be writable");
    }
    let schema = load_output_schema(path.to_str().unwrap()).expect("schema should load");
    let output = normalize_output_response(&schema, "{\n  \"answer\": \"ok\"\n}")
        .expect("compliant JSON should normalize");
    assert_eq!(output, r#"{"answer":"ok"}"#);
}

#[test]
fn normalize_output_response_rejects_prose_around_json() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("strict-json.schema.json");
    {
        let mut f = std::fs::File::create(&path).expect("file should be creatable");
        f.write_all(br#"{"type":"object"}"#)
            .expect("file should be writable");
    }
    let schema = load_output_schema(path.to_str().unwrap()).expect("schema should load");
    let error = normalize_output_response(&schema, "Here is your JSON: {\"ok\":true}")
        .expect_err("prose must not be accepted as schema-constrained output");
    assert!(error.contains("not valid JSON"));
}

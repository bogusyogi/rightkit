//! Registry consumer for rightkit-context-protocol 0.2.2: builds against the published API only.
use rightkit_context_protocol::{
    canonical_json_of, canonicalize, digest_str, operations::operations_slice, ContextPacketV1,
    ContextPacketV2, ContextPacketVersion, ContextPacketVersionError, SHAPES,
};

fn check(ok: bool, what: &str) {
    if !ok {
        eprintln!("FAIL: {what}");
        std::process::exit(1);
    }
    println!("ok: {what}");
}

fn shape_fixture(name: &str) -> serde_json::Value {
    let Some(shape) = SHAPES.iter().find(|s| s.name == name) else {
        check(false, &format!("SHAPES carries {name}"));
        unreachable!();
    };
    match serde_json::from_str(shape.fixture) {
        Ok(value) => value,
        Err(error) => {
            check(false, &format!("{name} fixture is JSON: {error}"));
            unreachable!();
        }
    }
}

fn main() {
    check(
        !SHAPES.is_empty()
            && SHAPES
                .iter()
                .all(|s| !s.schema.is_empty() && !s.fixture.is_empty()),
        "every contract shape embeds its schema and golden fixture",
    );
    check(
        !operations_slice().is_empty(),
        "the operation index is populated",
    );
    let value = serde_json::json!({"b": 1, "a": [true, null]});
    check(
        canonicalize(&value) == r#"{"a":[true,null],"b":1}"#,
        "canonical JSON sorts keys and drops whitespace",
    );
    check(
        digest_str("x").starts_with("sha256:") && digest_str("x").len() == 71,
        "digests are sha256-prefixed hex",
    );

    let v1_value = shape_fixture("ContextPacketV1");
    let v1: Option<ContextPacketV1> = serde_json::from_value(v1_value.clone()).ok();
    check(
        v1.as_ref()
            .is_some_and(|p| canonical_json_of(p) == canonicalize(&v1_value)),
        "the v1 packet fixture round-trips to identical canonical bytes",
    );
    check(
        v1.as_ref()
            .is_some_and(|p| !canonical_json_of(p).contains("recoveryHandle")),
        "a v1 packet never serializes recoveryHandle",
    );
    let v1 = v1.unwrap_or_else(|| unreachable!());
    let lifted = ContextPacketV2::from(v1.clone());
    check(
        lifted.schema_version == 2 && lifted.blocks.iter().all(|b| b.recovery_handle.is_none()),
        "lifting v1 to v2 sets schemaVersion 2 and adds no recoveryHandle",
    );
    check(
        ContextPacketV1::try_from(lifted)
            .is_ok_and(|p| canonical_json_of(&p) == canonicalize(&v1_value)),
        "v1 lifted to v2 and back is byte-identical",
    );

    let v2_value = shape_fixture("ContextPacketV2");
    let v2: Option<ContextPacketV2> = serde_json::from_value(v2_value.clone()).ok();
    check(
        v2.as_ref()
            .is_some_and(|p| canonical_json_of(p) == canonicalize(&v2_value)),
        "the v2 packet fixture round-trips to identical canonical bytes",
    );
    check(
        v2.as_ref().is_some_and(|p| {
            p.schema_version == 2 && p.blocks.iter().any(|b| b.recovery_handle.is_some())
        }),
        "the v2 packet fixture carries a block recoveryHandle",
    );
    let mut v2_as_v1 = v2_value.clone();
    v2_as_v1["schemaVersion"] = serde_json::json!(1);
    check(
        serde_json::from_value::<ContextPacketV1>(v2_as_v1).is_err(),
        "a v1 reader refuses a block that carries recoveryHandle",
    );
    check(
        v2.is_some_and(|p| {
            ContextPacketV1::try_from(p)
                == Err(ContextPacketVersionError::RecoveryHandleRequiresV2 {
                    block: "cand-memory-lesson".into(),
                })
        }),
        "converting a v2 packet with recoveryHandle to v1 is refused",
    );

    check(
        ContextPacketVersion::default() == ContextPacketVersion::V1
            && ContextPacketVersion::negotiate(&[]) == Ok(ContextPacketVersion::V1)
            && ContextPacketVersion::negotiate(&[1]) == Ok(ContextPacketVersion::V1),
        "packet v1 stays the default unless v2 is negotiated",
    );
    check(
        ContextPacketVersion::negotiate(&[1, 2]) == Ok(ContextPacketVersion::V2)
            && ContextPacketVersion::negotiate(&[2]) == Ok(ContextPacketVersion::V2),
        "a caller that lists 2 negotiates packet v2",
    );
    check(
        ContextPacketVersion::negotiate(&[3])
            == Err(ContextPacketVersionError::NoneAccepted { accepted: vec![3] })
            && ContextPacketVersion::from_schema_version(3)
                == Err(ContextPacketVersionError::Unsupported { found: 3 }),
        "an unsupported packet version is refused with a typed error",
    );
    println!("rightkit-context-protocol consumer: all checks passed");
}

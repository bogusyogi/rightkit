#![cfg(feature = "rightapps")]
use rightkit_models::{rightapps::*, *};
use serde_json::{json, Value};

fn vectors() -> Value {
    serde_json::from_str(include_str!("fixtures/runtime-envelope.json")).unwrap()
}
fn public_key() -> [u8; 32] {
    serde_json::from_value(vectors()["publicKey"].clone()).unwrap()
}

fn artifact_envelope(id: &str) -> Value {
    vectors()["artifacts"][id].clone()
}

#[test]
fn javascript_signer_vector_verifies_and_rejects_tampering() {
    let client = RuntimeArtifactClient::new("https://api.example.invalid", public_key()).unwrap();
    let value = vectors();
    let m = client.verify_envelope(&value["envelope"]).unwrap().manifest;
    assert_eq!(m.target.os, "any");
    assert_eq!(m.versions.provenance, "测试-é-🎙");
    for path in [
        "/manifest/object/sizeBytes",
        "/manifest/versions/model",
        "/signature/value",
        "/signature/keyId",
        "/signature/algorithm",
    ] {
        let mut tampered = value["envelope"].clone();
        let at = tampered.pointer_mut(path).unwrap();
        *at = if at.is_number() {
            json!(99)
        } else {
            json!("tampered")
        };
        assert!(client.verify_envelope(&tampered).is_err(), "{path}");
    }
    let wrong_key = RuntimeArtifactClient::new(
        "https://api.example.invalid",
        [
            115, 7, 50, 136, 83, 85, 196, 64, 12, 17, 85, 146, 164, 44, 145, 184, 176, 39, 125, 70,
            12, 178, 181, 213, 156, 30, 40, 21, 167, 77, 93, 34,
        ],
    )
    .unwrap();
    assert!(matches!(
        wrong_key.verify_envelope(&value["envelope"]),
        Err(RuntimeArtifactError::SignatureMismatch)
    ));
    let mut extra = value["envelope"].clone();
    extra["manifest"]["extra"] = json!(1);
    assert!(matches!(
        client.verify_envelope(&extra),
        Err(RuntimeArtifactError::InvalidManifest)
    ));
    for field in ["pointerKey", "object", "provenance", "target", "versions"] {
        let mut missing = value["envelope"].clone();
        missing["manifest"].as_object_mut().unwrap().remove(field);
        assert!(client.verify_envelope(&missing).is_err());
    }
}

/// Lane/bucket contract (#903). private-r2 admits exactly {rightsites-updates, rightapps-updates}; public-r2 admits
/// exactly {rightsites-downloads, rightapps-downloads}; the manifest names the real bucket. Mirrors the matrix in
/// `packages/release/runtime-artifact-manifest.test.mjs` (same cases, same expected outcomes).
#[test]
fn lane_bucket_contract_admits_current_and_legacy_buckets_only() {
    let client = RuntimeArtifactClient::new("https://api.example.invalid", public_key()).unwrap();
    let value = vectors();
    let lanes = &value["lanes"];
    // The legacy private vector is the original one, byte for byte.
    assert_eq!(lanes["legacyPrivate"], value["envelope"]);
    // (vector, delivery, tier, bucket): all four admitted cases, signed by the JS signer.
    for (name, delivery, tier, bucket) in [
        ("legacyPrivate", "private-r2", "pro", "rightapps-updates"),
        ("legacyPublic", "public-r2", "public", "rightapps-downloads"),
        (
            "rightsitesPrivate",
            "private-r2",
            "pro",
            "rightsites-updates",
        ),
        (
            "rightsitesPublic",
            "public-r2",
            "public",
            "rightsites-downloads",
        ),
    ] {
        let m = client.verify_envelope(&lanes[name]).unwrap().manifest;
        assert_eq!(m.distribution.delivery, delivery, "{name}");
        assert_eq!(m.entitlement.tier, tier, "{name}");
        assert_eq!(m.distribution.bucket.as_deref(), Some(bucket), "{name}");
    }
    // Correctly signed over their canonical bytes but outside the contract: only the lane check can refuse them.
    for name in [
        "unknownBucket",
        "privateNamesRightsitesDownloads",
        "privateNamesLegacyDownloads",
        "publicNamesRightsitesUpdates",
        "publicNamesLegacyUpdates",
        "privateNullBucket",
    ] {
        assert!(
            matches!(
                client.verify_envelope(&lanes["refused"][name]),
                Err(RuntimeArtifactError::InvalidManifest)
            ),
            "{name}"
        );
    }
    // The same refusals by editing an admitted vector: the lane check runs before the signature check.
    for (base, bucket) in [
        ("rightsitesPrivate", json!("other-updates")),
        ("rightsitesPrivate", json!("rightsites-downloads")),
        ("legacyPrivate", json!("rightapps-downloads")),
        ("rightsitesPublic", json!("rightsites-updates")),
        ("legacyPublic", json!("rightapps-updates")),
        ("rightsitesPublic", json!("")),
        ("legacyPrivate", json!(null)),
    ] {
        let mut edited = lanes[base].clone();
        edited["manifest"]["distribution"]["bucket"] = bucket.clone();
        assert!(
            matches!(
                client.verify_envelope(&edited),
                Err(RuntimeArtifactError::InvalidManifest)
            ),
            "{base} -> {bucket}"
        );
    }
    // An admitted bucket is still signed: moving a vector to the other admitted bucket breaks the signature.
    for (base, bucket) in [
        ("legacyPrivate", "rightsites-updates"),
        ("rightsitesPrivate", "rightapps-updates"),
        ("legacyPublic", "rightsites-downloads"),
        ("rightsitesPublic", "rightapps-downloads"),
    ] {
        let mut edited = lanes[base].clone();
        edited["manifest"]["distribution"]["bucket"] = json!(bucket);
        assert!(
            matches!(
                client.verify_envelope(&edited),
                Err(RuntimeArtifactError::SignatureMismatch)
            ),
            "{base} -> {bucket}"
        );
    }
}

#[test]
fn artifact_ids_are_signed_independently_and_legacy_serialization_is_stable() {
    let client = RuntimeArtifactClient::new("https://api.example.invalid", public_key()).unwrap();
    let value = vectors();
    let legacy = client.verify_envelope(&value["envelope"]).unwrap();
    assert!(serde_json::to_value(&legacy.manifest)
        .unwrap()
        .get("artifactId")
        .is_none());

    let ids = [
        "qwen3-base",
        "qwen3-chat",
        "qwen3-code",
        "qwen3-embed",
        "qwen3-instruct",
        "qwen3-vision",
    ];
    for (index, id) in ids.into_iter().enumerate() {
        let envelope = artifact_envelope(id);
        let manifest = client.verify_envelope(&envelope).unwrap().manifest;
        assert_eq!(manifest.artifact_id.as_deref(), Some(id));
        assert_eq!(manifest.object.filename, format!("qwen-{}.gguf", index + 1));
        let expected_pointer =
            format!("genright/runtime-artifacts/tts-model/{id}/any/any/current/manifest.json");
        assert_eq!(
            manifest.pointer_key.as_deref(),
            Some(expected_pointer.as_str())
        );
    }
}

#[test]
fn artifact_id_slug_and_null_validation_is_strict() {
    let client = RuntimeArtifactClient::new("https://api.example.invalid", public_key()).unwrap();
    for invalid in [
        "",
        "Upper",
        "bad_id",
        "bad--id",
        "-leading",
        "trailing-",
        "a/b",
    ] {
        let mut value = artifact_envelope("qwen3-base");
        value["manifest"]["artifactId"] = json!(invalid);
        assert!(
            matches!(
                client.verify_envelope(&value),
                Err(RuntimeArtifactError::InvalidManifest)
            ),
            "{invalid:?}"
        );
    }
    let mut too_long = artifact_envelope("qwen3-base");
    too_long["manifest"]["artifactId"] = json!("a".repeat(129));
    assert!(matches!(
        client.verify_envelope(&too_long),
        Err(RuntimeArtifactError::InvalidManifest)
    ));
    let mut null = artifact_envelope("qwen3-base");
    null["manifest"]["artifactId"] = Value::Null;
    assert!(matches!(
        client.verify_envelope(&null),
        Err(RuntimeArtifactError::InvalidManifest)
    ));
}

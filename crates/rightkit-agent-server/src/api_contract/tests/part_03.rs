#[test]
fn daemon_api_endpoint_manifest_has_no_duplicate_method_path_pairs() {
    let mut pairs = std::collections::BTreeSet::new();
    for endpoint in DAEMON_API_ENDPOINTS {
        assert!(
            pairs.insert((endpoint.method, endpoint.path)),
            "duplicate endpoint {} {}",
            endpoint.method,
            endpoint.path
        );
    }
}

#[test]
fn daemon_api_endpoint_manifest_does_not_advertise_session_import() {
    for endpoint in DAEMON_API_ENDPOINTS {
        assert_ne!(
            endpoint.path, "/sessions/import",
            "the cross-harness session import route was rejected in \
             docs/research/competitive-landscape.md A1 and must not \
             appear in the public endpoint manifest"
        );
    }
}

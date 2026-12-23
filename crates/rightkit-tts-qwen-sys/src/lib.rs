#![allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    clippy::missing_safety_doc,
    clippy::useless_transmute
)]

include!(concat!(env!("OUT_DIR"), "/bindings.rs"));

#[cfg(test)]
#[path = "../bindings_stamp.rs"]
mod bindings_stamp;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_add_graph() {
        unsafe {
            let params = ggml_init_params {
                mem_size: 16 * 1024 * 1024,
                mem_buffer: core::ptr::null_mut(),
                no_alloc: false,
            };
            let ctx = ggml_init(params);
            assert!(!ctx.is_null());

            let a = ggml_new_tensor_1d(ctx, ggml_type_GGML_TYPE_F32, 1);
            let b = ggml_new_tensor_1d(ctx, ggml_type_GGML_TYPE_F32, 1);
            assert!(!ggml_set_f32(a, 2.0).is_null());
            assert!(!ggml_set_f32(b, 3.0).is_null());
            let sum = ggml_add(ctx, a, b);

            let gf = ggml_new_graph(ctx);
            ggml_build_forward_expand(gf, sum);
            let status = ggml_graph_compute_with_ctx(ctx, gf, 1);
            assert_eq!(status, ggml_status_GGML_STATUS_SUCCESS);
            let v = ggml_get_f32_1d(sum, 0);
            assert!((v - 5.0).abs() < 1e-5);

            ggml_free(ctx);
        }
    }

    #[test]
    fn smoke_quantized_cast_roundtrip() {
        unsafe {
            let params = ggml_init_params {
                mem_size: 16 * 1024 * 1024,
                mem_buffer: core::ptr::null_mut(),
                no_alloc: false,
            };
            let ctx = ggml_init(params);
            assert!(!ctx.is_null());

            let q = ggml_new_tensor_1d(ctx, ggml_type_GGML_TYPE_Q8_0, 32);
            assert!(!q.is_null());

            let src = (0..32).map(|i| i as f32 * 0.125).collect::<Vec<_>>();
            let q_nbytes = ggml_nbytes(q);
            let mut q_data = vec![0u8; q_nbytes];
            let written = ggml_quantize_chunk(
                ggml_type_GGML_TYPE_Q8_0,
                src.as_ptr(),
                q_data.as_mut_ptr().cast(),
                0,
                1,
                32,
                core::ptr::null(),
            );
            assert_eq!(written, q_data.len());
            core::ptr::copy_nonoverlapping(q_data.as_ptr(), ggml_get_data(q).cast(), q_data.len());

            let out = ggml_cast(ctx, q, ggml_type_GGML_TYPE_F32);
            let gf = ggml_new_graph(ctx);
            ggml_build_forward_expand(gf, out);
            let status = ggml_graph_compute_with_ctx(ctx, gf, 1);
            assert_eq!(status, ggml_status_GGML_STATUS_SUCCESS);

            let mut recovered = vec![0.0f32; 32];
            core::ptr::copy_nonoverlapping(ggml_get_data_f32(out), recovered.as_mut_ptr(), 32);
            for (expected, actual) in src.iter().zip(recovered.iter()) {
                assert!((expected - actual).abs() < 0.25);
            }

            ggml_free(ctx);
        }
    }

    /// Checked-in bindings that predate the stamp. Each must still be regenerated
    /// on its own host before it can be stamped (Windows: GenRight, see VERSIONS.md).
    const PENDING_UNSTAMPED: &[&str] = &["bindings-x86_64-pc-windows-msvc.rs"];

    fn crate_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    /// Version from the `**Reported version**` line of VERSIONS.md (e.g. `0.9.8`).
    fn versions_md_version(versions: &str) -> String {
        let line = versions
            .lines()
            .find(|line| line.contains("**Reported version**"))
            .expect("VERSIONS.md has a **Reported version** line");
        line.rsplit("**")
            .nth(1)
            .expect("version wrapped in ** in VERSIONS.md")
            .trim()
            .to_string()
    }

    fn pinned_ggml_version() -> (String, String) {
        let dir = crate_dir();
        let versions = std::fs::read_to_string(dir.join("VERSIONS.md")).expect("read VERSIONS.md");
        let cmake = std::fs::read_to_string(dir.join("vendor/ggml/CMakeLists.txt"))
            .expect("read vendored ggml CMakeLists.txt");
        let vendored = crate::bindings_stamp::ggml_version_from_cmake(&cmake)
            .expect("vendored ggml CMakeLists.txt declares GGML_VERSION_*");
        (versions_md_version(&versions), vendored)
    }

    fn bindings_files() -> Vec<std::path::PathBuf> {
        let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(crate_dir())
            .expect("read crate dir")
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                name.starts_with("bindings-") && name.ends_with(".rs")
            })
            .collect();
        files.sort();
        files
    }

    #[test]
    fn versions_md_matches_vendored_ggml() {
        let (documented, vendored) = pinned_ggml_version();
        assert_eq!(
            documented, vendored,
            "VERSIONS.md reported version must equal vendor/ggml/CMakeLists.txt"
        );
    }

    #[test]
    fn checked_in_bindings_match_vendored_headers() {
        let dir = crate_dir();
        let (ggml, _) = pinned_ggml_version();
        let headers = crate::bindings_stamp::ggml_headers_digest(&dir.join("vendor/ggml/include"))
            .expect("digest vendored ggml headers");
        let files = bindings_files();
        assert!(
            !files.is_empty(),
            "no checked-in bindings-<target>.rs found"
        );
        let mut stale = Vec::new();
        for path in &files {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let target = name
                .strip_prefix("bindings-")
                .and_then(|rest| rest.strip_suffix(".rs"))
                .expect("bindings file name");
            let contents = std::fs::read_to_string(path).expect("read bindings file");
            if PENDING_UNSTAMPED.contains(&name.as_str()) {
                assert!(
                    crate::bindings_stamp::parse_stamp(&contents).is_none(),
                    "{name} is listed as pending but already carries a stamp; remove it from PENDING_UNSTAMPED"
                );
                continue;
            }
            match crate::bindings_stamp::parse_stamp(&contents) {
                None => stale.push(format!("{name}: no ggml-sys-stamp line; regenerate it")),
                Some(stamp) => {
                    if stamp.target != target {
                        stale.push(format!("{name}: stamped for target {}", stamp.target));
                    }
                    if stamp.ggml != ggml {
                        stale.push(format!("{name}: ggml {} != pinned {ggml}", stamp.ggml));
                    }
                    if stamp.headers != headers {
                        stale.push(format!(
                            "{name}: headers {} != vendored {headers}; regenerate",
                            stamp.headers
                        ));
                    }
                }
            }
        }
        assert!(
            stale.is_empty(),
            "stale checked-in bindings:\n{}",
            stale.join("\n")
        );
        for pending in PENDING_UNSTAMPED {
            assert!(
                dir.join(pending).is_file(),
                "PENDING_UNSTAMPED entry {pending} no longer exists"
            );
        }
    }
}

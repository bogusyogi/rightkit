//! Windows: with no runtime selected and `ORT_DYLIB_PATH` unset, the implicit initialisation of a
//! session build refuses with an `Err` and never reaches the system loader. Own binary: the
//! environment state is per process.
#![cfg(all(target_os = "windows", feature = "session"))]

use rightkit_onnx::ort_environment;

#[test]
fn session_environment_refuses_unset() {
    std::env::remove_var("ORT_DYLIB_PATH");
    let Err(error) = ort_environment() else {
        panic!("must be refused");
    };
    let error = error.to_string();
    assert!(error.contains("hangs at session init"), "{error}");
}

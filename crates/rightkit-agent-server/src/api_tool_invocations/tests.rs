mod tests {
    // Env and state guards are held across `.await` on purpose in tests that share them.
    #![allow(clippy::await_holding_lock)]
    include!("tests_helpers.rs");
    include!("tests_routes_storage.rs");
    include!("tests_replay_matrix.rs");
    include!("tests_cancel_openapi.rs");
}

//! Where the example server takes its HTTP bearer token from.

/// Managed-host marker: the RightKit build broker socket, set for managed runtimes.
pub const MANAGED_HOST_MARKER: &str = "RIGHTKIT_BUILD_BROKER_SOCKET";
/// Bearer-token variable this example would read from the environment.
pub const TOKEN_ENV: &str = "EXAMPLE_TOKEN";

pub fn is_managed_host(env: impl Fn(&str) -> Option<String>) -> bool {
    env(MANAGED_HOST_MARKER).is_some_and(|v| !v.is_empty())
}

/// Resolves the HTTP bearer token. On managed hosts the environment is never a
/// secret source: the error names the variable only, never its value, and the
/// server does not start unauthenticated. This example has no protected
/// credential source wired, so managed `http` mode always refuses.
pub fn http_token(
    managed: bool,
    env_token: Option<String>,
) -> std::result::Result<Option<String>, String> {
    if managed {
        return Err(format!(
            "MANAGED_HOST_ENV_SECRET_REFUSED: {TOKEN_ENV} is not read on managed hosts; \
             provision the bearer token in the OS credential store"
        ));
    }
    Ok(env_token)
}

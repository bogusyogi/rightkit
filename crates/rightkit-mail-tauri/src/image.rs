//! The responder of the image protocol: cached, normalized remote and inline images served
//! straight to the webview (`<scheme>://localhost/<hash>`), so bytes never cross IPC as base64.

/// A response with `status` and no body.
fn empty_response(status: tauri::http::StatusCode) -> tauri::http::Response<Vec<u8>> {
    let mut response = tauri::http::Response::new(Vec::new());
    *response.status_mut() = status;
    response
}

/// Register on the app's builder with `register_asynchronous_uri_scheme_protocol`, under the
/// scheme the mail host names.
pub fn image_protocol<R: tauri::Runtime>(
    _ctx: tauri::UriSchemeContext<'_, R>,
    request: tauri::http::Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    let hash = request.uri().path().trim_start_matches('/').to_string();
    // The cache read is file I/O: keep it off the protocol thread.
    tauri::async_runtime::spawn_blocking(move || {
        responder.respond(match rightkit_mail_engine::images::cached_image(&hash) {
            Some((mime, bytes)) => tauri::http::Response::builder()
                .status(200)
                .header(tauri::http::header::CONTENT_TYPE, mime)
                .header("Cache-Control", "private, max-age=86400")
                .body(bytes)
                .unwrap_or_else(|_| empty_response(tauri::http::StatusCode::INTERNAL_SERVER_ERROR)),
            None => empty_response(tauri::http::StatusCode::NOT_FOUND),
        });
    });
}

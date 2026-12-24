//! The ranged document stream of a viewer: DOCX up to the binary cap, images up to the size they
//! open at, PDF range-read, nothing else.

use std::sync::OnceLock;

use rightkit_docs::files::{stream_extensions, MAX_BINARY_BYTES, MAX_IMAGE_BYTES};
use rightkit_tauri_shell::stream::{self, StreamPolicy};
use tauri::http::{Request, Response};
use tauri::{Builder, Manager, Runtime};

use super::path_broker::PathBroker;

/// PDFs are range-loaded by the renderer, so this only bounds what a single token may address.
const MAX_PDF_BYTES: u64 = 8 * 1024 * 1024 * 1024;

pub fn policy() -> &'static StreamPolicy {
    static POLICY: OnceLock<StreamPolicy> = OnceLock::new();
    POLICY.get_or_init(|| {
        StreamPolicy {
            max_bytes: MAX_BINARY_BYTES,
            extensions: Some(stream_extensions().into_iter().map(str::to_owned).collect()),
            ..StreamPolicy::default()
        }
        .with_kind_cap("image", MAX_IMAGE_BYTES)
        .with_kind_cap("pdf", MAX_PDF_BYTES)
    })
}

/// Serve one request. Validation stays on the calling thread and the body is read on its own
/// thread, which then calls `respond`.
pub fn serve<F>(broker: &PathBroker, request: &Request<Vec<u8>>, respond: F)
where
    F: FnOnce(Response<Vec<u8>>) + Send + 'static,
{
    stream::serve(broker.upstream(), policy(), request, respond);
}

/// Register `scheme` on the builder. The app manages the [`PathBroker`] before the first request.
pub fn register<R: Runtime>(builder: Builder<R>, scheme: &'static str) -> Builder<R> {
    builder.register_asynchronous_uri_scheme_protocol(scheme, |ctx, request, responder| {
        let broker = ctx.app_handle().state::<PathBroker>();
        serve(broker.inner(), &request, move |response| {
            responder.respond(response)
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn an_image_that_opens_also_streams() {
        assert_eq!(
            policy().max_bytes_for(Path::new("scan.png")),
            MAX_IMAGE_BYTES
        );
        assert_eq!(policy().max_bytes_for(Path::new("book.pdf")), MAX_PDF_BYTES);
        assert_eq!(
            policy().max_bytes_for(Path::new("letter.docx")),
            MAX_BINARY_BYTES
        );
    }
}

//! Registry consumer for rightkit-google-apis 0.1.0: builds against the published API only.
//! It never contacts Google.
use rightkit_google_apis::gmail::{decode_b64url, encode_raw, send_message, UNCERTAIN_SEND_PREFIX};
use rightkit_google_apis::google::{hold_writes, Google, GoogleError, WRITES_HELD};
use rightkit_google_apis::oauth::{run_flow, SCOPE};
use std::future::Future;
use std::task::{Context, Poll, Waker};

fn check(ok: bool, what: &str) {
    if !ok {
        eprintln!("FAIL: {what}");
        std::process::exit(1);
    }
    println!("ok: {what}");
}

/// The result of a future that finishes on its first poll. A held write does: it is refused
/// before anything that would wait, so no runtime is needed.
fn at_once<F: Future>(future: F) -> F::Output {
    match std::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(output) => output,
        Poll::Pending => {
            eprintln!("FAIL: a held write waited instead of being refused");
            std::process::exit(1);
        }
    }
}

fn held(result: Result<(), GoogleError>) -> bool {
    matches!(
        result,
        Err(e @ GoogleError::Http { status: 403, .. })
            if !e.delivery_uncertain() && e.to_string().contains(WRITES_HELD)
    )
}

static REFUSED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn main() {
    check(
        SCOPE.split(' ').any(|s| s.ends_with("/gmail.modify")),
        "the scope set includes gmail.modify",
    );
    check(
        SCOPE.split(' ').any(|s| s == "openid"),
        "the scope set includes openid",
    );
    let mime = "Subject: hi\r\n\r\nbody?>";
    check(
        decode_b64url(&encode_raw(mime)) == mime.as_bytes(),
        "a raw message round-trips through base64url",
    );
    hold_writes(|what| REFUSED.lock().unwrap().push(what.to_string()));
    let g = Google::new("id".into(), "secret".into(), "refresh".into());
    let url = "https://gmail.googleapis.com/gmail/v1/users/me/messages/send";
    check(
        held(at_once(g.post_no_content(url, &()))),
        "a held POST is refused",
    );
    check(
        held(at_once(g.put_json::<_, ()>(url, &()))),
        "a held PUT is refused",
    );
    check(
        held(at_once(g.patch_json::<_, ()>(url, &()))),
        "a held PATCH is refused",
    );
    check(
        held(at_once(g.delete_no_content(url))),
        "a held DELETE is refused",
    );
    check(
        held(at_once(g.upload_multipart::<()>(
            url,
            &Default::default(),
            "text/plain",
            Vec::new(),
        ))),
        "a held upload is refused",
    );
    check(
        matches!(
            at_once(send_message("id", "secret", "refresh", mime, None)),
            Err(e) if !e.starts_with(UNCERTAIN_SEND_PREFIX) && e.contains(WRITES_HELD)
        ),
        "a held send is a plain failure, not an uncertain one",
    );
    check(
        matches!(
            at_once(run_flow("id".into(), "secret".into())),
            Err(e) if e == WRITES_HELD
        ),
        "a held sign-in is refused",
    );
    let refused = REFUSED.lock().unwrap();
    check(
        refused.first().map(String::as_str) == Some("POST gmail.googleapis.com")
            && refused.last().map(String::as_str) == Some("sign-in"),
        "each refusal is reported by method and host",
    );
    println!("rightkit-google-apis consumer: all checks passed");
}

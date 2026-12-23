use super::*;
use std::io::{Cursor, Read as _, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

const SESSION: &str = "00000000-0000-0000-0000-000000000000";
const OTHER_SESSION: &str = "11111111-1111-1111-1111-111111111111";

/// The path-grant seam: a single switch for whether the document is still granted.
struct Grants(AtomicBool);

impl Grants {
    fn open() -> Self {
        Self(AtomicBool::new(true))
    }
}

impl PathGrants for Grants {
    fn normalize_existing_file(&self, path: &str) -> Result<PathBuf, String> {
        std::fs::canonicalize(path).map_err(|e| e.to_string())
    }
    fn path_to_string(&self, path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }
    fn require_granted_normalized(&self, _: &Path, what: &str) -> Result<(), String> {
        if self.0.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(format!("{what} is not authorized"))
        }
    }
    fn require_existing_file(&self, _: &str) -> Result<String, String> {
        unimplemented!()
    }
    fn require_write_target(&self, _: &str) -> Result<String, String> {
        unimplemented!()
    }
    fn record_write_target(&self, _: &Path) -> Result<(), String> {
        unimplemented!()
    }
    fn grant_existing_file_path(&self, _: &Path) -> Result<String, String> {
        unimplemented!()
    }
    fn register_known_stored_path(&self, _: &str) -> Result<String, String> {
        unimplemented!()
    }
    fn grant_stream_token(&self, _: &str) -> Result<String, String> {
        unimplemented!()
    }
    fn revoke_path(&self, _: &str) -> Result<(), String> {
        unimplemented!()
    }
}

fn document() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.md");
    std::fs::write(&path, "# note").unwrap();
    let path = path.to_string_lossy().into_owned();
    (dir, path)
}

fn response(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

fn ok(mime: &str, body: &[u8]) -> Vec<u8> {
    response("200 OK", &format!("Content-Type: {mime}\r\n"), body)
}

/// A loopback server answering every connection with `reply`. Returns its origin.
fn serve(reply: Vec<u8>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(&reply);
        }
    });
    origin
}

fn loopback() -> RemoteImages {
    RemoteImages {
        address_policy: AddressPolicy::public_web().allow_loopback(),
        ..RemoteImages::default()
    }
}

fn allow(images: &RemoteImages, grants: &Grants, path: &str, origin: &str) -> Result<(), String> {
    images.set_origin(
        grants,
        path.to_string(),
        SESSION.to_string(),
        Some(origin.to_string()),
        true,
    )
}

fn run<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn fetch(
    images: &RemoteImages,
    grants: &Grants,
    path: &str,
    source: &str,
) -> Result<RemoteImage, String> {
    run(images.fetch(
        grants,
        path.to_string(),
        SESSION.to_string(),
        source.to_string(),
    ))
}

/// Serve `reply` from loopback, allow its origin and fetch from it.
fn fetch_reply(reply: Vec<u8>) -> Result<RemoteImage, String> {
    let (_dir, path) = document();
    let (images, grants) = (loopback(), Grants::open());
    let origin = serve(reply);
    allow(&images, &grants, &path, &origin).unwrap();
    fetch(&images, &grants, &path, &format!("{origin}/a.png#part"))
}

fn encoded(image: image::DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, format).unwrap();
    out.into_inner()
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let image = image::DynamicImage::ImageLuma8(image::GrayImage::new(width, height));
    encoded(image, ImageFormat::Png)
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

/// A PNG with an animation-control chunk after its header.
fn apng() -> Vec<u8> {
    let still = png(2, 2);
    // 8-byte signature, then the 25-byte header chunk.
    let (head, tail) = still.split_at(33);
    let chunk = [b"acTL".as_slice(), &1u32.to_be_bytes(), &0u32.to_be_bytes()].concat();
    [
        head,
        &8u32.to_be_bytes(),
        &chunk,
        &crc32(&chunk).to_be_bytes(),
        tail,
    ]
    .concat()
}

#[test]
fn returns_an_allowed_png_and_jpeg() {
    let body = png(3, 2);
    let image = fetch_reply(ok("Image/PNG; charset=binary", &body)).unwrap();
    assert_eq!(image.mime, "image/png");
    assert_eq!(image.base64, STANDARD.encode(&body));

    let body = encoded(
        image::DynamicImage::ImageRgb8(image::RgbImage::new(3, 2)),
        ImageFormat::Jpeg,
    );
    let image = fetch_reply(ok("image/jpeg", &body)).unwrap();
    assert_eq!(image.mime, "image/jpeg");
}

#[test]
fn refuses_urls_that_are_not_plain_http_origins() {
    let (_dir, path) = document();
    let (images, grants) = (loopback(), Grants::open());
    let long = format!("https://example.com/{}", "a".repeat(MAX_URL_BYTES));
    for source in [
        "file:///etc/hosts",
        "data:image/png;base64,AA==",
        "https://user@example.com",
        "https://user:pw@example.com",
        "not a url",
        long.as_str(),
    ] {
        assert!(allow(&images, &grants, &path, source).is_err(), "{source}");
        assert!(fetch(&images, &grants, &path, source).is_err(), "{source}");
    }
    assert_eq!(
        allow(&images, &grants, &path, "https://example.com/path"),
        Err("Invalid image origin".into())
    );
}

#[test]
fn a_grant_needs_a_session_an_origin_and_a_granted_document() {
    let (_dir, path) = document();
    let (images, grants) = (loopback(), Grants::open());
    let origin = "https://example.com".to_string();
    assert!(images
        .set_origin(&grants, path.clone(), "short".into(), Some(origin), true)
        .is_err());
    assert_eq!(
        images.set_origin(&grants, path.clone(), SESSION.into(), None, true),
        Err("An image origin is required".into())
    );
    assert!(allow(&images, &grants, "/no/such/file", "https://example.com").is_err());
    grants.0.store(false, Ordering::SeqCst);
    assert!(allow(&images, &grants, &path, "https://example.com").is_err());
}

#[test]
fn caps_the_origins_of_one_document() {
    let (_dir, path) = document();
    let (images, grants) = (loopback(), Grants::open());
    for n in 0..MAX_ORIGINS {
        allow(&images, &grants, &path, &format!("https://h{n}.example")).unwrap();
    }
    allow(&images, &grants, &path, "https://h0.example").unwrap();
    assert_eq!(
        allow(&images, &grants, &path, "https://extra.example"),
        Err("Too many image origins in this document".into())
    );
}

#[test]
fn fetches_only_with_a_live_grant_for_that_document_session_and_origin() {
    const REFUSED: &str = "Image origin is not allowed for this document";
    let (_dir, path) = document();
    let (images, grants) = (loopback(), Grants::open());
    let origin = serve(ok("image/png", &png(1, 1)));
    let source = format!("{origin}/a.png");
    let refused = |images: &RemoteImages| fetch(images, &grants, &path, &source).unwrap_err();

    assert_eq!(refused(&images), REFUSED);
    allow(&images, &grants, &path, "https://example.com").unwrap();
    assert_eq!(refused(&images), REFUSED);
    allow(&images, &grants, &path, &origin).unwrap();
    assert!(fetch(&images, &grants, &path, &source).is_ok());
    assert_eq!(
        run(images.fetch(&grants, path.clone(), OTHER_SESSION.into(), source.clone())).unwrap_err(),
        REFUSED
    );
    images
        .set_origin(
            &grants,
            path.clone(),
            SESSION.into(),
            Some(origin.clone()),
            false,
        )
        .unwrap();
    assert_eq!(refused(&images), REFUSED);
    allow(&images, &grants, &path, &origin).unwrap();
    images
        .set_origin(&grants, path.clone(), SESSION.into(), None, false)
        .unwrap();
    assert_eq!(refused(&images), REFUSED);
    allow(&images, &grants, &path, &origin).unwrap();
    grants.0.store(false, Ordering::SeqCst);
    assert!(fetch(&images, &grants, &path, &source).is_err());
    images.revoke_closed_document(&grants);
    grants.0.store(true, Ordering::SeqCst);
    assert_eq!(refused(&images), REFUSED);
}

#[test]
fn never_connects_to_a_private_address() {
    let (_dir, path) = document();
    let (images, grants) = (RemoteImages::default(), Grants::open());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    for origin in [
        format!("http://127.0.0.1:{port}"),
        format!("http://localhost:{port}"),
        "http://10.0.0.1".to_string(),
        "http://169.254.169.254".to_string(),
    ] {
        allow(&images, &grants, &path, &origin).unwrap();
        assert_eq!(
            fetch(&images, &grants, &path, &format!("{origin}/a.png")).unwrap_err(),
            "Couldn't load remote image",
            "{origin}"
        );
    }
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn refuses_redirects_to_another_origin_and_redirect_loops() {
    let other = serve(ok("image/png", &png(1, 1)));
    let away = response("302 Found", &format!("Location: {other}/a.png\r\n"), b"");
    assert_eq!(fetch_reply(away).unwrap_err(), "Couldn't load remote image");
    let again = response("302 Found", "Location: /again\r\n", b"");
    assert_eq!(
        fetch_reply(again).unwrap_err(),
        "Couldn't load remote image"
    );
}

#[test]
fn refuses_bad_status_type_and_content() {
    let body = png(1, 1);
    let missing = response("404 Not Found", "Content-Type: image/png\r\n", &body);
    assert!(fetch_reply(missing).is_err());
    assert_eq!(
        fetch_reply(ok("image/svg+xml", b"<svg/>")).unwrap_err(),
        "Remote image must be PNG or JPEG"
    );
    assert_eq!(
        fetch_reply(ok("image/jpeg", &body)).unwrap_err(),
        "Remote image does not match its content type"
    );
    assert_eq!(
        fetch_reply(ok("image/png", &body[..12])).unwrap_err(),
        "Invalid remote image"
    );
    assert_eq!(
        fetch_reply(ok("image/png", &apng())).unwrap_err(),
        "Animated remote images are unsupported"
    );
}

#[test]
fn caps_bytes_dimensions_and_pixels() {
    let mut big = png(1, 1);
    big.resize(MAX_IMAGE_BYTES + 1, 0);
    assert_eq!(
        fetch_reply(ok("image/png", &big)).unwrap_err(),
        "Couldn't load remote image"
    );
    assert!(fetch_reply(ok("image/png", &png(MAX_IMAGE_DIMENSION + 1, 1))).is_err());
    assert!(fetch_reply(ok("image/png", &png(1, MAX_IMAGE_DIMENSION + 1))).is_err());
    assert_eq!(
        fetch_reply(ok("image/png", &png(4097, 4097))).unwrap_err(),
        "Remote image dimensions exceed the limit"
    );
}

#[test]
fn gives_up_on_a_silent_server() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (_dir, path) = document();
    let (images, grants) = (loopback(), Grants::open());
    allow(&images, &grants, &path, &origin).unwrap();
    let started = std::time::Instant::now();
    assert_eq!(
        fetch(&images, &grants, &path, &format!("{origin}/a.png")).unwrap_err(),
        "Couldn't load remote image"
    );
    assert!(started.elapsed() < Duration::from_secs(30));
    drop(listener);
}

#[test]
fn caps_outstanding_requests() {
    let (_dir, path) = document();
    let (images, grants) = (loopback(), Grants::open());
    allow(&images, &grants, &path, "https://example.com").unwrap();
    let _held = images
        .requests
        .try_acquire_many(MAX_OUTSTANDING_REQUESTS as u32)
        .unwrap();
    assert_eq!(
        fetch(&images, &grants, &path, "https://example.com/a.png").unwrap_err(),
        "Too many image requests"
    );
}

#[test]
fn a_queued_request_expires_when_its_origin_is_withdrawn() {
    let (_dir, path) = document();
    let (images, grants) = (Arc::new(loopback()), Arc::new(Grants::open()));
    allow(&images, &grants, &path, "https://example.com").unwrap();
    run(async {
        let held = images
            .connections
            .acquire_many(MAX_CONNECTIONS as u32)
            .await
            .unwrap();
        let queued = tokio::spawn({
            let (images, grants, path) = (images.clone(), grants.clone(), path.clone());
            async move {
                images
                    .fetch(
                        &*grants,
                        path,
                        SESSION.into(),
                        "https://example.com/a.png".into(),
                    )
                    .await
            }
        });
        tokio::task::yield_now().await;
        assert!(!queued.is_finished());
        images
            .set_origin(&*grants, path.clone(), SESSION.into(), None, false)
            .unwrap();
        drop(held);
        assert_eq!(
            queued.await.unwrap().unwrap_err(),
            "Image permission expired"
        );
    });
}

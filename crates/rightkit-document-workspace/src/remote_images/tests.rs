use super::*;
use std::io::{Cursor, Read as _, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const SESSION: &str = "00000000-0000-0000-0000-000000000000";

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
    fn granted_at_or_above_by_text(&self, _: &str) -> bool {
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

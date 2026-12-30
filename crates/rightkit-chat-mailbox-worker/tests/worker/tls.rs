//! A Claude cloud machine reaches the mailbox only through `HTTPS_PROXY`, and trusts only what `SSL_CERT_FILE` names.
//! The client runs in a child process of this test program, so that those variables are its alone.

use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair};
use rightkit_chat_mailbox::client::{
    Client, Config, Connection, Identity, Inbox, Outcome, Peer, Received, Stored, Trust,
};
use rightkit_circle_key::{Keys, Sign};
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;

use crate::net::Forwarder;
use crate::support::{circle, Party, Worker, WAIT};

struct Nothing;

impl Inbox for Nothing {
    fn store(&mut self, _: &Received) -> Stored {
        Stored::Kept
    }
}

struct Authority {
    issuer: Issuer<'static, KeyPair>,
    pem: String,
}

fn authority() -> Authority {
    let mut params = CertificateParams::new(Vec::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let key = KeyPair::generate().unwrap();
    let pem = params.self_signed(&key).unwrap().pem();
    Authority {
        issuer: Issuer::new(params, key),
        pem,
    }
}

/// Ends TLS for 127.0.0.1 and passes the bytes to `upstream`.
async fn tls_front(authority: &Authority, upstream: String) -> String {
    let mut params = CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let key = KeyPair::generate().unwrap();
    let cert = params.signed_by(&key, &authority.issuer).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(
        tokio_rustls::rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from(cert.der().to_vec())],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
    )
    .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (acceptor, upstream) = (acceptor.clone(), upstream.clone());
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(stream).await else {
                    return;
                };
                if let Ok(mut server) = tokio::net::TcpStream::connect(upstream).await {
                    let _ = tokio::io::copy_bidirectional(&mut tls, &mut server).await;
                }
            });
        }
    });
    address
}

/// What the child is told: the address, who it is, who the other is, and what must happen.
const FRONT: &str = "RK_TLS_FRONT";
const SENDER: &str = "RK_TLS_SENDER";
const RECEIVER: &str = "RK_TLS_RECEIVER";
const EXPECT: &str = "RK_TLS_EXPECT";
const CHILD: &str = "tls::the_client_of_the_child_process";

fn told(party: &Party) -> String {
    [
        party.address.clone(),
        hex::encode(party.seeds.0),
        hex::encode(party.seeds.1),
    ]
    .join(",")
}

fn party(told: &str) -> (Identity, Peer) {
    let mut parts = told.split(',');
    let address = parts.next().unwrap().to_string();
    let mut seed = || <[u8; 32]>::try_from(hex::decode(parts.next().unwrap()).unwrap()).unwrap();
    let keys = Keys::from_seeds(&seed(), &seed()).unwrap();
    let peer = Peer::new(
        address.clone(),
        keys.sign_public(),
        keys.public().enc.clone(),
    );
    (Identity::Device { address, keys }, peer)
}

/// Does nothing unless the test below started it.
#[tokio::test(flavor = "multi_thread")]
async fn the_client_of_the_child_process() {
    let Ok(front) = std::env::var(FRONT) else {
        return;
    };
    let url = format!("https://{front}");
    let (identity, me) = party(&std::env::var(SENDER).unwrap());
    let sender = Client::start(Config::new(&url, identity, Trust::default()), Nothing).unwrap();
    let mut connection = sender.connection();
    if std::env::var(EXPECT).unwrap() == "refused" {
        let why = tokio::time::timeout(
            WAIT,
            connection.wait_for(|c| matches!(c, Connection::Waiting(_))),
        )
        .await
        .expect("refused")
        .unwrap()
        .clone();
        assert!(
            matches!(&why, Connection::Waiting(e) if e.starts_with("TLS:")),
            "{why:?}"
        );
        return;
    }
    let (identity, other) = party(&std::env::var(RECEIVER).unwrap());
    let mut trust = Trust::default();
    trust.computers = vec![me];
    let _receiver = Client::start(Config::new(&url, identity, trust), Nothing).unwrap();
    let mut connection = sender.connection();
    tokio::time::timeout(
        WAIT + Duration::from_secs(5),
        connection.wait_for(|c| *c == rightkit_chat_mailbox::client::Connection::Connected),
    )
    .await
    .expect("connected")
    .unwrap();
    let envelope = sender.seal(&other, b"through both").unwrap();
    let mut outcome = sender.send(envelope);
    tokio::time::timeout(
        WAIT + Duration::from_secs(5),
        outcome.wait_for(|o| *o == Outcome::Delivered),
    )
    .await
    .expect("delivered")
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn https_proxy_and_the_system_certificates_are_honoured() {
    let owner = Party::device();
    let other = Party::device();
    let worker = Worker::start(&circle(&[(&owner, true), (&other, false)]), &[]);
    let proxy = Forwarder::proxy();
    let ours = authority();
    let strange = authority();
    let front = tls_front(&ours, worker.host.clone()).await;
    let dir = std::env::temp_dir().join(format!("rk-mailbox-tls-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A root the system does not have is refused; the one it has is accepted.
    for (roots, expect) in [(&strange, "refused"), (&ours, "delivered")] {
        let file = dir.join(format!("{expect}.pem"));
        std::fs::write(&file, &roots.pem).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap());
        for name in ["https_proxy", "no_proxy", "ALL_PROXY", "all_proxy"] {
            child.env_remove(name);
        }
        child
            .args(["--exact", CHILD, "--nocapture"])
            .env("HTTPS_PROXY", format!("http://{}", proxy.address))
            .env("NO_PROXY", "")
            .env("SSL_CERT_FILE", &file)
            .env(FRONT, &front)
            .env(SENDER, told(&owner))
            .env(RECEIVER, told(&other))
            .env(EXPECT, expect);
        let ran = tokio::task::spawn_blocking(move || child.output().unwrap())
            .await
            .unwrap();
        let said = String::from_utf8_lossy(&ran.stdout);
        assert!(
            ran.status.success() && said.contains("1 passed"),
            "{expect}: {said}"
        );
    }
    let asked = proxy.asked.lock().unwrap().clone();
    assert!(
        !asked.is_empty()
            && asked
                .iter()
                .all(|line| line.starts_with("CONNECT 127.0.0.1:"))
    );
    let _ = std::fs::remove_dir_all(dir);
}

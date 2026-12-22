//! Creates and removes a made-up alias through a canned transport. Offline.

use std::sync::atomic::{AtomicUsize, Ordering};

use rightkit_email_alias::{
    create, remove, AliasError, AliasId, CreateRequest, OwnerApproval, Provider, RawReply, Request,
    Token, Transport,
};
use zeroize::Zeroizing;

struct Canned {
    status: u16,
    body: &'static str,
    sent: AtomicUsize,
}

impl Canned {
    fn new(status: u16, body: &'static str) -> Self {
        Canned {
            status,
            body,
            sent: AtomicUsize::new(0),
        }
    }
}

impl Transport for Canned {
    fn send(&self, request: &Request) -> Result<RawReply, AliasError> {
        self.sent.fetch_add(1, Ordering::SeqCst);
        assert_eq!(request.host(), "app.simplelogin.io");
        Ok(RawReply {
            status: self.status,
            body: self.body.as_bytes().to_vec(),
        })
    }
}

fn site(name: &str) -> CreateRequest {
    CreateRequest {
        for_domain: name.to_string(),
        note: "made up".to_string(),
    }
}

fn main() {
    let token = Token::new(Zeroizing::new("made-up-token".to_string())).expect("token");
    let ok = Canned::new(201, r#"{"id":7,"email":"shop.x1@example.com","enabled":true}"#);
    let make = |transport: &Canned, name: &str| {
        create(
            transport,
            Provider::SimpleLogin,
            &token,
            &site(name),
            OwnerApproval::granted_by_owner(),
        )
    };
    let alias = make(&ok, "shop.example.com").expect("create");
    assert_eq!(alias.address, "shop.x1@example.com");
    assert_eq!(alias.id.as_str(), "7");
    assert!(make(&ok, "not a site").is_err());
    assert_eq!(ok.sent.load(Ordering::SeqCst), 1, "a refused site sends nothing");

    let unclear = Canned::new(201, r#"{"id":7}"#);
    assert_eq!(
        make(&unclear, "shop.example.com"),
        Err(AliasError::CreatedUnconfirmed)
    );
    assert!(make(&Canned::new(302, ""), "shop.example.com").is_err());

    let gone = Canned::new(200, r#"{"deleted":true}"#);
    let drop_alias = |id: &AliasId| {
        remove(
            &gone,
            Provider::SimpleLogin,
            &token,
            id,
            OwnerApproval::granted_by_owner(),
        )
    };
    drop_alias(&alias.id).expect("remove");
    let other = AliasId::parse(Provider::Fastmail, "masked-1").expect("id");
    assert_eq!(drop_alias(&other), Err(AliasError::InvalidAliasId));
    assert_eq!(gone.sent.load(Ordering::SeqCst), 1);
    println!("rightkit-email-alias consumer: ok");
}

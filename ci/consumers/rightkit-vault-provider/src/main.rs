//! Uses the published crate as a phone's provider would, with made-up names and no vault.
use std::path::Path;

use rightkit_vault_provider::{ops, Layout};

fn check(ok: bool, what: &str) -> Result<(), String> {
    ok.then_some(()).ok_or_else(|| what.to_string())
}

fn main() -> Result<(), String> {
    let layout = Layout {
        vault_dir: "vault".into(),
        vault_file: "example.vault".into(),
        passkey_record_field: "record".into(),
        passkey_rp_id_field: "rp_id".into(),
        passkey_credential_id_field: "credential_id".into(),
        login_password_field: "password".into(),
        app_bindings_field: "apps".into(),
    };
    check(layout.validate().is_ok(), "a plain layout is valid")?;
    let mut outside = layout.clone();
    outside.vault_file = "../example.vault".into();
    check(
        outside.validate().is_err(),
        "a name that leaves the folder is refused",
    )?;

    let path = layout.vault_path(Path::new("no-such-folder"));
    check(
        path.ends_with("vault/example.vault"),
        "the path is made of the host's names",
    )?;
    for key in [&[0u8; 32][..], &[0u8; 7][..]] {
        let refused = ops::fill_items(&path, &layout, key).err();
        check(
            refused.is_some_and(|f| !f.code.is_empty()),
            "no vault is a refusal with a code",
        )?;
    }

    let reply = ops::envelope_secret(ops::generate(r#"{"length":24,"symbols":false}"#));
    let reply = std::str::from_utf8(&reply).map_err(|e| e.to_string())?;
    check(
        reply.starts_with(r#"{"ok":true,"#),
        "a secret reply says ok first",
    )?;
    let longest = reply.split('"').map(|part| part.chars().count()).max();
    check(longest >= Some(24), "the password has the length asked for")?;

    let unbound = ops::decide_app_binding("[]", "com.example.app", &"ab".repeat(32));
    let unbound = ops::envelope(unbound);
    check(
        unbound.contains(r#""bound":false"#),
        "an app nobody named is not bound",
    )?;
    println!("rightkit-vault-provider 0.1.0 registry consumer: ok");
    Ok(())
}

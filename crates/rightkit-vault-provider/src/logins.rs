//! Saved logins: which items may be offered to the target in front of the person, and the one secret read (the password,
//! after the person verified). The target is described by facts, and the decision is made here, through the matcher:
//!
//! * **A web page** is believed only when the app that reports it is trusted to. For a framework-verified origin the
//!   platform has already resolved it against its privileged-browser allowlist. Otherwise the reporting app's package and
//!   signing certificate must be on the allowlist given with the request, or the report is refused. A page then matches an
//!   item only through `WebBinding` (scheme, host and port equal after normalisation; the saved origin plus the owner's
//!   explicit aliases; never a registrable-domain or substring match).
//! * **A native app** matches an item only when the item lists that package and signing certificate (`decide_app`). The
//!   item lists them in the non-secret field named by the [`Layout`], one `android:<package>:<64 hex digits>` per line.
//!   Other platforms' lines are ignored here.
//!
//! No decision here depends on a title, a label or a window.

use std::collections::BTreeMap;

use rightkit_password_vault::{
    decide_app, AppId, ItemDraft, ItemKind, ItemSummary, MatchPolicy, SecretString, Vault,
    WebBinding,
};
use serde_json::Value;

use crate::assetlinks;
use crate::error::Failure;
use crate::layout::Layout;
use crate::store;

const MAX_PACKAGE: usize = 255;
const MAX_ORIGIN: usize = 2048;
const MAX_TITLE: usize = 300;
const MAX_USERNAME: usize = 1024;
const MAX_PASSWORD: usize = 4096;
const MAX_SIGNERS: usize = 8;

/// The facts about the target of a fill or a save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The app the platform verified as the foreground app or the caller.
    pub package: String,
    pub signer_cert_sha256: Vec<String>,
    /// The page origin that app reports, if it reports one.
    pub web_origin: Option<String>,
    /// The platform resolved `web_origin` against its privileged-browser allowlist itself.
    pub origin_framework_verified: bool,
    /// The privileged-browser allowlist text, when the platform did not resolve the origin.
    pub allowlist: Option<String>,
}

impl Target {
    pub fn parse(text: &str) -> Result<Target, Failure> {
        let value: Value =
            serde_json::from_str(text).map_err(|_| Failure::malformed("target json"))?;
        let map = value.as_object().ok_or(Failure::malformed("target json"))?;
        let optional_text = |name: &str, max: usize| -> Result<Option<String>, Failure> {
            match map.get(name) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) if s.len() <= max => Ok(Some(s.clone())),
                _ => Err(Failure::malformed("target field")),
            }
        };
        let mut signer_cert_sha256 = Vec::new();
        match map.get("signer_cert_sha256") {
            None | Some(Value::Null) => {}
            Some(Value::Array(items)) if items.len() <= MAX_SIGNERS => {
                for item in items {
                    let digest = item.as_str().ok_or(Failure::malformed("target signer"))?;
                    signer_cert_sha256.push(digest.to_string());
                }
            }
            _ => return Err(Failure::malformed("target signers")),
        }
        Ok(Target {
            package: optional_text("package", MAX_PACKAGE)?.unwrap_or_default(),
            signer_cert_sha256,
            web_origin: optional_text("web_origin", MAX_ORIGIN)?,
            origin_framework_verified: map
                .get("origin_framework_verified")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            allowlist: optional_text("allowlist", assetlinks::MAX_TEXT)?,
        })
    }
}

/// What the target resolved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Web { origin: String },
    App { app: AppId, binding_line: String },
}

fn reporter(target: &Target) -> Result<(AppId, String), Failure> {
    let [cert] = target.signer_cert_sha256.as_slice() else {
        return Err(Failure::caller_refused(
            "the app must have one signing certificate",
        ));
    };
    let app = assetlinks::observed_app(&target.package, cert)
        .map_err(|_| Failure::caller_refused("package name or certificate"))?;
    // The binding line always carries the 64 hex digits, so the colon form and the plain form bind the same app.
    // `observed_app` has already accepted only hex digits and colons.
    let digits: String = cert
        .chars()
        .filter(|c| *c != ':')
        .collect::<String>()
        .to_ascii_lowercase();
    let line = format!("android:{}:{}", target.package, digits);
    Ok((app, line))
}

/// Resolves the facts, or refuses.
pub fn scope(target: &Target) -> Result<Scope, Failure> {
    let Some(origin) = &target.web_origin else {
        let (app, binding_line) = reporter(target)?;
        return Ok(Scope::App { app, binding_line });
    };
    let trusted = if target.origin_framework_verified {
        true
    } else if let Some(allowlist) = &target.allowlist {
        let browsers = assetlinks::privileged_browsers(allowlist)?;
        let (app, _) = reporter(target)?;
        assetlinks::is_listed(&browsers, &app)
    } else {
        false
    };
    if !trusted {
        return Err(Failure::caller_refused(
            "the app reporting this page is not a privileged browser",
        ));
    }
    Ok(Scope::Web {
        origin: origin.clone(),
    })
}

/// The apps an item lists in the app-bindings field. A line that is not `android:<package>:<64 hex>` is ignored.
pub fn saved_apps(item: &ItemSummary, layout: &Layout) -> Vec<AppId> {
    let Some(text) = item.fields.get(&layout.app_bindings_field) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| line.trim().strip_prefix("android:"))
        .filter_map(|rest| rest.rsplit_once(':'))
        .filter_map(|(package, cert)| AppId::android(package, cert).ok())
        .collect()
}

/// May this item be offered to this scope.
pub fn item_matches(scope: &Scope, item: &ItemSummary, layout: &Layout) -> bool {
    if item.kind != ItemKind::Login {
        return false;
    }
    match scope {
        Scope::Web { origin } => {
            let policy = MatchPolicy::default();
            let Some((first, rest)) = item.origins.split_first() else {
                return false;
            };
            let aliases: Vec<&str> = rest.iter().map(String::as_str).collect();
            WebBinding::new(first, &aliases, &policy)
                .is_ok_and(|binding| binding.decide(origin, &policy).is_fill())
        }
        Scope::App { app, .. } => decide_app(&saved_apps(item, layout), app).is_fill(),
    }
}

/// The identity a listing returns: `{id, title, username}`. No secret.
pub fn identity(item: &ItemSummary) -> Value {
    serde_json::json!({
        "id": item.id,
        "title": item.title,
        "username": item.username.clone().unwrap_or_default(),
    })
}

/// The one saved login a new password for `username` may replace: `Some` only when exactly one login offered to the
/// target has that very user name and a password, and it has one live revision. None, or several, means a new login.
pub fn update_candidate(
    vault: &Vault,
    layout: &Layout,
    target: &Target,
    username: &str,
) -> Result<Option<ItemSummary>, Failure> {
    let scope = scope(target)?;
    if username.is_empty() {
        return Ok(None);
    }
    let mut found = store::visible_items(vault)?.into_iter().filter(|item| {
        item_matches(&scope, item, layout)
            && item.username.as_deref() == Some(username)
            && item.secret_fields.contains(&layout.login_password_field)
    });
    let (Some(only), None) = (found.next(), found.next()) else {
        return Ok(None);
    };
    let one_revision = vault.heads(&only.id)?.len() == 1;
    Ok(one_revision.then_some(only))
}

/// The bounds on the user name and password of a saved login.
pub(crate) fn fits(username: &str, password: &str) -> bool {
    username.len() <= MAX_USERNAME && !password.is_empty() && password.len() <= MAX_PASSWORD
}

/// Builds the draft of a new login for a target. Validates the fields first; nothing is written here.
pub fn new_login_draft(
    vault: &Vault,
    layout: &Layout,
    target: &Target,
    title: &str,
    username: &str,
    password: &str,
) -> Result<ItemDraft, Failure> {
    let scope = scope(target)?;
    // A save sheet that names no title takes the site's name.
    let title = match (title.trim(), &scope) {
        ("", Scope::Web { origin }) => origin.trim_start_matches("https://"),
        (given, _) => given,
    };
    if title.is_empty() || title.len() > MAX_TITLE || !fits(username, password) {
        return Err(Failure::malformed("login fields"));
    }
    let mut origins = Vec::new();
    let mut fields = BTreeMap::new();
    match &scope {
        Scope::Web { origin } => origins.push(origin.clone()),
        Scope::App { binding_line, .. } => {
            fields.insert(layout.app_bindings_field.clone(), binding_line.clone());
        }
    }
    let mut secrets = BTreeMap::new();
    secrets.insert(
        layout.login_password_field.clone(),
        SecretString::new(password.to_string()),
    );
    Ok(ItemDraft {
        id: None,
        collection: store::target_collection(vault)?,
        kind: ItemKind::Login,
        title: title.to_string(),
        username: (!username.is_empty()).then(|| username.to_string()),
        origins,
        fields,
        secrets,
        meta: None,
        keep_history: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::synthetic;
    use rightkit_password_vault::ItemMeta;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    // Synthetic certificate digests: repeated patterns, not any real certificate.
    const CERT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const CERT_OTHER: &str = "ff23456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn login(origins: &[&str], bindings: Option<&str>) -> ItemSummary {
        let mut fields = BTreeMap::new();
        if let Some(text) = bindings {
            fields.insert("app_bindings".to_string(), text.to_string());
        }
        ItemSummary {
            id: "item-1".to_string(),
            collection: "c".to_string(),
            kind: ItemKind::Login,
            title: "Example".to_string(),
            username: Some("person".to_string()),
            origins: origins.iter().map(|o| o.to_string()).collect(),
            fields,
            secret_fields: vec!["password".to_string()],
            meta: ItemMeta::default(),
            revision: 1,
            updated_at: 0,
        }
    }

    fn page(origin: &str) -> Scope {
        Scope::Web {
            origin: origin.to_string(),
        }
    }

    #[test]
    fn a_page_matches_only_its_saved_origin_and_explicit_aliases() {
        let layout = synthetic();
        let item = login(&["https://example.com", "https://login.example.net"], None);
        assert!(item_matches(&page("https://example.com"), &item, &layout));
        assert!(item_matches(
            &page("https://login.example.net"),
            &item,
            &layout
        ));
        for phish in [
            "https://example.com.evil.test",
            "https://evil-example.com",
            "https://login.example.com",
            "http://example.com",
            "https://example.com:8443",
            "https://xn--exmple-cua.com",
            "https://example.com@evil.test",
            "https://EXAMPLE.com.evil.test",
        ] {
            assert!(!item_matches(&page(phish), &item, &layout), "{phish}");
        }
    }

    #[test]
    fn an_item_with_no_saved_origin_matches_no_page() {
        assert!(!item_matches(
            &page("https://example.com"),
            &login(&[], None),
            &synthetic()
        ));
    }

    fn app_scope(package: &str, cert: &str) -> Option<Scope> {
        AppId::android(package, cert).ok().map(|app| Scope::App {
            app,
            binding_line: String::new(),
        })
    }

    #[test]
    fn an_app_matches_only_the_package_and_certificate_the_item_lists() {
        let layout = synthetic();
        let line = format!("android:com.example.app:{CERT}");
        let item = login(&[], Some(&line));
        let verdict = |package: &str, cert: &str| {
            app_scope(package, cert).map(|scope| item_matches(&scope, &item, &layout))
        };
        assert_eq!(verdict("com.example.app", CERT), Some(true));
        assert_eq!(verdict("com.example.app", CERT_OTHER), Some(false));
        assert_eq!(verdict("com.example.app2", CERT), Some(false));
        assert_eq!(verdict("com.Example.app", CERT), Some(false));
    }

    #[test]
    fn other_platforms_lines_and_junk_in_app_bindings_are_ignored() {
        let text = format!("macos:com.example.Vault:ABCDE12345\n\nandroid:nonsense\nandroid:com.example.app:{CERT}\n");
        let apps = saved_apps(&login(&[], Some(&text)), &synthetic());
        assert_eq!(apps.len(), 1);
    }

    fn target(origin: Option<&str>, verified: bool, allowlist: Option<&str>) -> Target {
        Target {
            package: "com.example.browser".to_string(),
            signer_cert_sha256: vec![CERT.to_string()],
            web_origin: origin.map(str::to_string),
            origin_framework_verified: verified,
            allowlist: allowlist.map(str::to_string),
        }
    }

    fn allowlist(cert: &str) -> String {
        format!(
            r#"{{"apps":[{{"type":"android","info":{{"package_name":"com.example.browser","signatures":[{{"build":"release","cert_fingerprint_sha256":"{cert}"}}]}}}}]}}"#
        )
    }

    #[test]
    fn an_unprivileged_app_cannot_claim_a_web_domain_for_autofill() {
        let claim = target(
            Some("https://example.com"),
            false,
            Some(&allowlist(CERT_OTHER)),
        );
        assert_eq!(scope(&claim).err().map(|f| f.code), Some("caller_refused"));
        let none = target(Some("https://example.com"), false, None);
        assert_eq!(scope(&none).err().map(|f| f.code), Some("caller_refused"));
        let empty = target(Some("https://example.com"), false, Some(r#"{"apps":[]}"#));
        assert_eq!(scope(&empty).err().map(|f| f.code), Some("caller_refused"));
    }

    #[test]
    fn a_listed_browser_or_a_framework_verified_origin_is_believed() {
        let listed = target(Some("https://example.com"), false, Some(&allowlist(CERT)));
        assert_eq!(
            scope(&listed).ok(),
            Some(Scope::Web {
                origin: "https://example.com".to_string()
            })
        );
        let framework = target(Some("https://example.com"), true, None);
        assert!(scope(&framework).is_ok());
    }

    #[test]
    fn target_json_reads_the_facts() {
        let parsed = Target::parse(&format!(
            r#"{{"package":"com.example.app","signer_cert_sha256":["{CERT}"],"web_origin":null,"origin_framework_verified":false}}"#
        ));
        assert_eq!(parsed.map(|t| t.web_origin).ok(), Some(None));
        assert!(Target::parse("[]").is_err());
    }

    #[test]
    fn a_new_login_for_an_app_binds_that_app_and_nothing_else() -> TestResult {
        let layout = synthetic();
        let app = Target {
            package: "com.example.app".to_string(),
            signer_cert_sha256: vec![CERT.to_string()],
            web_origin: None,
            origin_framework_verified: false,
            allowlist: None,
        };
        // Synthetic secrets made at run time, so no secret literal sits in the source.
        let vault_password = ["synthetic", "vault", "1"].join("-");
        let login_password = ["synthetic", "pass", "2"].join("-");
        let vault = Vault::create_in_memory(
            &vault_password,
            "Personal",
            rightkit_password_vault::KdfParams::minimum(),
        )?;
        let draft = new_login_draft(&vault, &layout, &app, "Example", "person", &login_password)?;
        assert_eq!(draft.kind, ItemKind::Login);
        assert!(draft.origins.is_empty());
        let line = draft.fields.get("app_bindings").ok_or("no binding")?;
        assert_eq!(line, &format!("android:com.example.app:{CERT}"));
        assert!(new_login_draft(&vault, &layout, &app, "  ", "person", "x").is_err());
        Ok(())
    }

    // The colon form of CERT (95 characters): the same certificate, as the platform may report it.
    const CERT_COLONS: &str = "01:23:45:67:89:ab:cd:ef:01:23:45:67:89:ab:cd:ef:01:23:45:67:89:ab:cd:ef:01:23:45:67:89:ab:cd:ef";

    #[test]
    fn a_colon_form_certificate_binds_the_same_app_as_the_hex_form() {
        let layout = synthetic();
        let app = Target {
            package: "com.example.app".to_string(),
            signer_cert_sha256: vec![CERT_COLONS.to_string()],
            web_origin: None,
            origin_framework_verified: false,
            allowlist: None,
        };
        let line = match scope(&app) {
            Ok(Scope::App { binding_line, .. }) => binding_line,
            _ => String::new(),
        };
        assert_eq!(line, format!("android:com.example.app:{CERT}"));
        let item = login(&[], Some(&line));
        assert_eq!(saved_apps(&item, &layout).len(), 1);
        assert!(scope(&app).is_ok_and(|s| item_matches(&s, &item, &layout)));
    }

    #[test]
    fn a_trashed_login_is_no_match() -> TestResult {
        let layout = synthetic();
        let web = target(Some("https://example.com"), true, None);
        let vault_password = ["synthetic", "vault", "3"].join("-");
        let login_password = ["synthetic", "pass", "4"].join("-");
        let mut vault = Vault::create_in_memory(
            &vault_password,
            "Personal",
            rightkit_password_vault::KdfParams::minimum(),
        )?;
        let draft = new_login_draft(&vault, &layout, &web, "Example", "person", &login_password)?;
        let id = vault.save(draft, 1_000)?.id;
        let found = update_candidate(&vault, &layout, &web, "person")?;
        assert_eq!(found.map(|item| item.id), Some(id.clone()));
        vault.trash(&id, 2_000)?;
        assert!(update_candidate(&vault, &layout, &web, "person")?.is_none());
        assert!(store::visible_items(&vault)?.is_empty());
        Ok(())
    }
}

//! The app's manifest file as the native manifest: the pinned version, and exactly the document
//! list the renderer declares (`publicUrl` as `url`).

use std::sync::{Arc, Mutex};

use rightkit_tauri_shell::host::{LegalCreateRequest, LegalReceiptStore, LegalRecord};
use serde_json::{json, Value};

use super::*;

const MANIFEST: &str = r#"{
  "acceptanceVersion": "2030-01-01",
  "documents": [
    {"id": "license", "role": "license", "title": "Licence", "version": "1",
     "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
     "publicUrl": "https://example.com/licence/", "treatment": "agree", "material": true},
    {"id": "notices", "role": "notices", "title": "Notices", "version": "1",
     "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
     "publicUrl": "https://example.com/notices/", "treatment": "acknowledge", "material": false}
  ]
}"#;

fn config(acceptance_version: &'static str) -> LegalConfig {
    LegalConfig {
        manifest_text: MANIFEST,
        acceptance_version,
        receipt_file: "legal.json",
        receipt_namespace: "examplemail.legal",
    }
}

#[derive(Clone, Default)]
struct MemoryStore(Arc<Mutex<Option<LegalRecord>>>);

impl LegalReceiptStore for MemoryStore {
    fn load(&self) -> Result<Option<LegalRecord>, HostError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, record: &LegalRecord) -> Result<(), HostError> {
        *self.0.lock().unwrap() = Some(record.clone());
        Ok(())
    }
    fn clear(&self) -> Result<(), HostError> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
    fn import_once(
        &self,
        _build: &mut dyn FnMut() -> Option<LegalRecord>,
    ) -> Result<Option<LegalRecord>, HostError> {
        self.load()
    }
}

fn declaration(documents: &[Value]) -> LegalCreateRequest {
    let hash = manifest_from(&config("2030-01-01"))
        .unwrap()
        .documents_hash()
        .to_string();
    serde_json::from_value(json!({
        "version": "2030-01-01",
        "documentsHash": hash,
        "documents": documents,
        "eligibilityBasis": "individual",
        "surface": "first_run",
    }))
    .expect("a declaration")
}

fn declared_documents() -> Vec<Value> {
    let file: Value = serde_json::from_str(MANIFEST).unwrap();
    file["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            json!({
                "id": d["id"], "role": d["role"], "title": d["title"], "url": d["publicUrl"],
                "version": d["version"], "sha256": d["sha256"], "treatment": d["treatment"],
                "material": d["material"],
            })
        })
        .collect()
}

#[test]
fn a_manifest_of_another_acceptance_version_is_refused() {
    assert!(manifest_from(&config("2030-02-02")).is_err());
}

#[test]
fn only_the_exact_declaration_of_the_manifest_is_accepted() {
    let store = MemoryStore::default();
    let service =
        LegalReceiptService::new(manifest_from(&config("2030-01-01")).unwrap(), store.clone());
    assert_eq!(service.read().unwrap(), None, "a fresh install");

    type Mutation = fn(&mut Vec<Value>);
    let mutations: [Mutation; 4] = [
        |docs| {
            docs.pop();
        },
        |docs| docs.reverse(),
        |docs| docs[0]["url"] = json!("https://evil.example/licence/"),
        |docs| docs[1]["material"] = json!(true),
    ];
    for mutate in mutations {
        let mut docs = declared_documents();
        mutate(&mut docs);
        let error = service.create(declaration(&docs)).unwrap_err();
        assert_eq!(error.code, "legal_documents_mismatch");
        assert!(store.load().unwrap().is_none());
    }

    let created = service
        .create(declaration(&declared_documents()))
        .expect("the manifest as declared");
    assert_eq!(service.read().unwrap(), Some(created));
}

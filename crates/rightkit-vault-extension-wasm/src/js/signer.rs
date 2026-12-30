//! The extension's half of the pairing with the desktop app (contract C7). The key pair is made once by WebCrypto and
//! cannot be exported; every request to the host is signed with it, with a counter higher than the last. The key and the
//! counter are kept in IndexedDB by one call, [`stored_record`]. Whether a request is accepted is the engine's decision.

use std::rc::Rc;

use data_encoding::BASE64;
use js_sys::{Array, Object, Promise, Uint8Array};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, JsFuture};
use web_sys::{CryptoKey, IdbDatabase, IdbFactory, IdbTransactionMode, SubtleCrypto};

use super::{call_async, get, global, js, object, Fail, Res, Turn};

/// The private key can be used to sign and nothing else: script can never read its bytes.
const EXTRACTABLE: bool = false;
const USAGES: [&str; 1] = ["sign"];
const DATABASE: &str = "vault-pairing";
const STORE: &str = "pairing";
const RECORD: &str = "key";

/// What the key is generated with, for the build's policy check.
#[wasm_bindgen]
pub fn signing_key_policy() -> JsValue {
    js(&serde_json::json!({ "extractable": EXTRACTABLE, "usages": USAGES }))
}

struct Record {
    keys: JsValue,
    counter: f64,
}

impl Record {
    fn to_js(&self) -> JsValue {
        object(&[("keys", &self.keys), ("counter", &self.counter.into())])
    }

    fn from_js(v: &JsValue) -> Option<Record> {
        let counter = get(v, "counter").as_f64()?;
        let keys = get(v, "keys");
        keys.is_object().then_some(Record { keys, counter })
    }
}

fn failed() -> Fail {
    Fail::Thrown(js_sys::Error::new("key_store").into())
}

fn subtle() -> SubtleCrypto {
    get(&global("crypto"), "subtle").unchecked_into()
}

fn algorithm(extra: (&str, &str)) -> Object {
    object(&[("name", &"ECDSA".into()), (extra.0, &extra.1.into())]).unchecked_into()
}

async fn generate() -> Res<JsValue> {
    let usages = Array::new();
    for usage in USAGES {
        usages.push(&usage.into());
    }
    let promise = subtle().generate_key_with_object(
        &algorithm(("namedCurve", "P-256")),
        EXTRACTABLE,
        &usages,
    )?;
    Ok(JsFuture::from(promise).await?)
}

async fn open() -> Res<IdbDatabase> {
    let factory: IdbFactory = global("indexedDB").dyn_into().map_err(|_| failed())?;
    let request = factory.open_with_u32(DATABASE, 1)?;
    let done = Promise::new(&mut |resolve, reject| {
        let opened = request.clone();
        let upgrade = Closure::once_into_js(move || {
            if let Ok(db) = opened.result() {
                let _ = db
                    .unchecked_into::<IdbDatabase>()
                    .create_object_store(STORE);
            }
        });
        request.set_onupgradeneeded(Some(upgrade.unchecked_ref()));
        request.set_onsuccess(Some(&resolve));
        request.set_onerror(Some(&reject));
    });
    JsFuture::from(done).await?;
    Ok(request.result()?.unchecked_into())
}

/// One read-and-write transaction over the record: what is kept (or `fresh`, when nothing is), with the counter raised
/// by `advance` and written back before anyone uses it. `None` when nothing is kept and no fresh key was given.
async fn transact(db: &IdbDatabase, fresh: Option<JsValue>, advance: f64) -> Res<Option<Record>> {
    let transaction = db.transaction_with_str_and_mode(STORE, IdbTransactionMode::Readwrite)?;
    let store = transaction.object_store(STORE)?;
    let request = store.get(&RECORD.into())?;
    let out = Rc::new(std::cell::RefCell::new(None::<Record>));
    let done = Promise::new(&mut |resolve, reject| {
        let (read, write, into, fresh) =
            (request.clone(), store.clone(), out.clone(), fresh.clone());
        let on_read = Closure::once_into_js(move || {
            let kept = read.result().ok().and_then(|v| Record::from_js(&v));
            let made = kept.is_none();
            let record = kept.or_else(|| fresh.map(|keys| Record { keys, counter: 0.0 }));
            if let Some(mut record) = record {
                record.counter += advance;
                if made || advance != 0.0 {
                    let _ = write.put_with_key(&record.to_js(), &RECORD.into());
                }
                *into.borrow_mut() = Some(record);
            }
        });
        request.set_onsuccess(Some(on_read.unchecked_ref()));
        transaction.set_oncomplete(Some(&resolve));
        transaction.set_onerror(Some(&reject));
        transaction.set_onabort(Some(&reject));
    });
    JsFuture::from(done).await?;
    let record = out.borrow_mut().take();
    Ok(record)
}

/// The one call that stores the pairing key: the kept key and counter, made on first use, the counter raised first when
/// a request is about to be signed.
async fn stored_record(advance: bool) -> Res<Record> {
    let step = if advance { 1.0 } else { 0.0 };
    let db = open().await?;
    let found = match transact(&db, None, step).await? {
        Some(record) => Some(record),
        // A key cannot be made inside a transaction: made outside, kept only if still none.
        None => transact(&db, Some(generate().await?), step).await?,
    };
    db.close();
    found.ok_or_else(failed)
}

/// A record kept by an injected store (`{load, save}`), as the tests use.
async fn injected_record(store: &JsValue, advance: bool) -> Res<Record> {
    let kept = call_async(store, "load", &[]).await?;
    let record = match Record::from_js(&kept) {
        Some(record) => record,
        None => {
            let record = Record {
                keys: generate().await?,
                counter: 0.0,
            };
            call_async(store, "save", &[&record.to_js()]).await?;
            record
        }
    };
    if !advance {
        return Ok(record);
    }
    // Kept before it is used: a counter is never signed twice.
    let next = Record {
        keys: record.keys,
        counter: record.counter + 1.0,
    };
    call_async(store, "save", &[&next.to_js()]).await?;
    Ok(next)
}

async fn public_key(keys: &JsValue) -> Res<String> {
    let key: CryptoKey = get(keys, "publicKey").unchecked_into();
    let raw = JsFuture::from(subtle().export_key("raw", &key)?).await?;
    Ok(BASE64.encode(&Uint8Array::new(&raw).to_vec()))
}

async fn signed(store: Option<JsValue>, method: String, params: JsValue) -> Res<JsValue> {
    let record = match &store {
        Some(store) => injected_record(store, true).await?,
        None => stored_record(true).await?,
    };
    let body = js_sys::JSON::stringify(&object(&[
        ("method", &method.into()),
        ("params", &params),
        ("counter", &record.counter.into()),
    ]))?;
    let body = String::from(body);
    let key: CryptoKey = get(&record.keys, "privateKey").unchecked_into();
    let bytes = Uint8Array::from(body.as_bytes());
    let signature = JsFuture::from(subtle().sign_with_object_and_buffer_source(
        &algorithm(("hash", "SHA-256")),
        &key,
        &bytes,
    )?)
    .await?;
    let signature = BASE64.encode(&Uint8Array::new(&signature).to_vec());
    Ok(object(&[
        ("key", &public_key(&record.keys).await?.into()),
        ("body", &body.into()),
        ("signature", &signature.into()),
    ]))
}

/// Signs requests, one at a time, so two never share a counter.
#[wasm_bindgen]
pub struct Signer {
    store: Option<JsValue>,
    turn: Rc<Turn>,
}

#[wasm_bindgen]
impl Signer {
    #[wasm_bindgen(constructor)]
    pub fn new(store: Option<js_sys::Object>) -> Signer {
        Signer {
            store: store.map(JsValue::from),
            turn: Turn::new(),
        }
    }

    pub fn public_key(&self) -> Promise {
        let (ticket, store) = (self.turn.take(), self.store.clone());
        future_to_promise(async move {
            let _turn = ticket.await;
            let record = match &store {
                Some(store) => injected_record(store, false).await,
                None => stored_record(false).await,
            }?;
            Ok(public_key(&record.keys).await?.into())
        })
    }

    pub fn sign(&self, method: String, params: JsValue) -> Promise {
        let (ticket, store) = (self.turn.take(), self.store.clone());
        future_to_promise(async move {
            let _turn = ticket.await;
            Ok(signed(store, method, params).await?)
        })
    }
}

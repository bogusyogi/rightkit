use rightkit_device::{DeviceService, MutationHook, SecureService, SecureStore, StorageOperation};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Barrier, Mutex,
};

struct MemoryStoreState<T> {
    value: Mutex<Option<T>>,
    fail_get: bool,
    fail_set: bool,
    fail_delete: bool,
    writes: AtomicUsize,
}

#[derive(Clone)]
struct MemoryStore<T> {
    state: Arc<MemoryStoreState<T>>,
}

impl<T> Default for MemoryStore<T> {
    fn default() -> Self {
        Self {
            state: Arc::new(MemoryStoreState {
                value: Mutex::new(None),
                fail_get: false,
                fail_set: false,
                fail_delete: false,
                writes: AtomicUsize::new(0),
            }),
        }
    }
}

impl<T> MemoryStore<T> {
    fn failing(operation: StorageOperation) -> Self {
        Self {
            state: Arc::new(MemoryStoreState {
                value: Mutex::new(None),
                fail_get: operation == StorageOperation::Get,
                fail_set: operation == StorageOperation::Set,
                fail_delete: operation == StorageOperation::Delete,
                writes: AtomicUsize::new(0),
            }),
        }
    }

    fn writes(&self) -> usize {
        self.state.writes.load(Ordering::SeqCst)
    }
}

impl<T: Clone> SecureStore<T> for MemoryStore<T> {
    fn get(&self) -> Result<Option<T>, String> {
        if self.state.fail_get {
            return Err("get failed".into());
        }
        Ok(self.state.value.lock().unwrap().clone())
    }

    fn set(&self, value: &T) -> Result<(), String> {
        if self.state.fail_set {
            return Err("set failed".into());
        }
        *self.state.value.lock().unwrap() = Some(value.clone());
        self.state.writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn delete(&self) -> Result<(), String> {
        if self.state.fail_delete {
            return Err("delete failed".into());
        }
        *self.state.value.lock().unwrap() = None;
        Ok(())
    }

    fn set_if_absent(&self, value: &T) -> Result<bool, String> {
        if self.state.fail_set {
            return Err("set failed".into());
        }
        // Check and store under the one lock every writer of this store takes.
        let mut slot = self.state.value.lock().unwrap();
        if slot.is_some() {
            return Ok(false);
        }
        *slot = Some(value.clone());
        self.state.writes.fetch_add(1, Ordering::SeqCst);
        Ok(true)
    }
}

#[derive(Default)]
struct RecordingHook(Mutex<Vec<&'static str>>);

impl<T> MutationHook<T> for RecordingHook {
    fn after_set(&self, _value: &T) {
        self.0.lock().unwrap().push("set");
    }

    fn after_delete(&self) {
        self.0.lock().unwrap().push("delete");
    }
}

#[test]
fn mutation_hook_is_infallible_and_only_runs_after_commit() {
    let failed_store = MemoryStore::<String>::failing(StorageOperation::Set);
    let hook = RecordingHook::default();
    let service = SecureService::new(&failed_store, &hook);
    let error = service.set(&"license-1".into()).unwrap_err();
    assert_eq!(error.operation, StorageOperation::Set);
    assert!(hook.0.lock().unwrap().is_empty());

    let store = MemoryStore::default();
    let service = SecureService::new(&store, &hook);
    service.set(&"license-1".to_string()).unwrap();
    service.delete().unwrap();
    assert_eq!(&*hook.0.lock().unwrap(), &["set", "delete"]);
}

#[test]
fn secure_service_preserves_typed_storage_operation_failures() {
    let hook = RecordingHook::default();

    let get_store = MemoryStore::<String>::failing(StorageOperation::Get);
    assert_eq!(
        SecureService::new(&get_store, &hook)
            .get()
            .unwrap_err()
            .operation,
        StorageOperation::Get
    );

    let set_store = MemoryStore::<String>::failing(StorageOperation::Set);
    assert_eq!(
        SecureService::new(&set_store, &hook)
            .set(&"license-1".into())
            .unwrap_err()
            .operation,
        StorageOperation::Set
    );

    let delete_store = MemoryStore::<String>::failing(StorageOperation::Delete);
    assert_eq!(
        SecureService::new(&delete_store, &hook)
            .delete()
            .unwrap_err()
            .operation,
        StorageOperation::Delete
    );
}

#[test]
fn device_get_or_create_is_serialized_and_owns_uuid_v4_generation() {
    let store = MemoryStore::<String>::default();
    let service = Arc::new(DeviceService::new(store.clone()));
    let barrier = Arc::new(Barrier::new(9));
    let mut threads = Vec::new();
    for _ in 0..8 {
        let service = Arc::clone(&service);
        let barrier = Arc::clone(&barrier);
        threads.push(std::thread::spawn(move || {
            barrier.wait();
            service.get_or_create().unwrap()
        }));
    }
    barrier.wait();
    let values: Vec<_> = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    assert!(values.iter().all(|value| value == &values[0]));
    let generated = &values[0];
    assert_eq!(generated.len(), 36);
    assert_eq!(generated.as_bytes()[14], b'4');
    assert!(matches!(
        generated.as_bytes()[19],
        b'8' | b'9' | b'a' | b'b'
    ));
    assert!(generated
        .chars()
        .enumerate()
        .all(
            |(index, character)| matches!(index, 8 | 13 | 18 | 23) && character == '-'
                || !matches!(index, 8 | 13 | 18 | 23) && character.is_ascii_hexdigit()
        ));
    assert_eq!(service.get().unwrap().as_deref(), Some(values[0].as_str()));
    assert_eq!(store.writes(), 1);
}

/// A store with no atomic create: it must inherit the fail-closed default.
#[derive(Default)]
struct NonAtomicStore(Mutex<Option<String>>);

impl SecureStore<String> for NonAtomicStore {
    fn get(&self) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn set(&self, value: &String) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(value.clone());
        Ok(())
    }
    fn delete(&self) -> Result<(), String> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

#[test]
fn set_if_absent_default_fails_closed_and_stores_nothing() {
    let store = NonAtomicStore::default();
    assert!(store.set_if_absent(&"device-1".to_string()).is_err());
    assert_eq!(store.get().unwrap(), None, "no check-then-set fallback");

    // Device creation over such a store refuses instead of minting non-atomically.
    let service = DeviceService::new(NonAtomicStore::default());
    let error = service.get_or_create().unwrap_err();
    assert_eq!(error.operation, StorageOperation::Set);
    assert_eq!(service.get().unwrap(), None);
}

#[test]
fn atomic_set_if_absent_creates_once_and_never_overwrites() {
    let store = MemoryStore::<String>::default();
    assert!(store.set_if_absent(&"first".to_string()).unwrap());
    assert!(!store.set_if_absent(&"second".to_string()).unwrap());
    assert_eq!(store.get().unwrap().as_deref(), Some("first"));
    assert_eq!(store.writes(), 1);
}

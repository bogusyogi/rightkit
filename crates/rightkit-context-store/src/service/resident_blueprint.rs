use super::*;

pub fn replace_resident_store(store: crate::MemoryStore) {
    *RESIDENT_STORE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(store);
}

pub fn release_resident_store(unloaded: &crate::MemoryStore, busy: impl FnOnce() -> bool) -> bool {
    let mut held = RESIDENT_STORE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if busy() {
        return false;
    }
    *held = Some(unloaded.clone());
    true
}

pub fn resident_store() -> Option<crate::MemoryStore> {
    RESIDENT_STORE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

pub fn resident_service_id() -> Option<&'static str> {
    RESIDENT_SERVICE_ID.get().map(String::as_str)
}

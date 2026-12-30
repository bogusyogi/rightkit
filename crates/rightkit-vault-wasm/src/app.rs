//! Which app this core serves. A web app is built for one app and selects it once, before its first call; Ward where
//! it selects none. Held for each thread, which in a browser is the one worker the core runs in.
#![deny(unsafe_code)]

use std::cell::Cell;

use rightkit_account_client::{AppProfile, WARD};

thread_local! {
    static APP: Cell<&'static AppProfile> = const { Cell::new(&WARD) };
}

/// Serve `app` on this thread from now on.
pub fn use_app(app: &'static AppProfile) {
    APP.set(app);
}

/// The app this thread serves.
pub fn app() -> &'static AppProfile {
    APP.get()
}

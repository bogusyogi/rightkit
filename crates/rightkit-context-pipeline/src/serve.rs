pub use rightkit_context_ledger::serve::*;

mod requests;
pub use requests::inherited_push_control;

thread_local! {
    pub static INHERITED_PUSH_CONTROL: std::cell::RefCell<Option<PushRequestControl>> =
        const { std::cell::RefCell::new(None) };
}

// rightkit-vault-cli 0.1.0 consumed by exact registry pin, outside the workspace.
// State: none. No files, no network, no process, no user data.
use std::cell::RefCell;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use rightkit_vault_cli::{
    ask, completions, envfile, plan, render, Action, Command, Engine, EngineError, OwnerError,
    Request, Setting, Shell,
};
use serde_json::{json, Value};

struct Scripted(RefCell<Vec<Value>>);

impl Engine for Scripted {
    fn call(&self, _method: &str, _params: Value) -> Result<Value, EngineError> {
        Ok(self.0.borrow_mut().remove(0))
    }
}

fn main() {
    let profile = envfile::parse("PLAIN=text\nTOKEN=example://item/password\n", "example")
        .expect("a profile");
    assert_eq!(profile.entries().len(), 2);
    assert!(matches!(profile.entries()[1].setting(), Setting::Secret(_)));
    assert!(envfile::parse("LD_PRELOAD=x", "example").is_err());

    let template = "a {{ example://item/password }} b";
    let refs = plan(template, "example").expect("a plan");
    let request = Request {
        action: Action::Inject,
        refs: refs.clone(),
        program: None,
        args: Vec::new(),
    };
    let cancel = AtomicBool::new(false);
    let engine = Scripted(RefCell::new(vec![
        json!({ "request": "1", "expires_in": 30 }),
        json!({ "state": "pending" }),
        json!({ "state": "approved", "values": ["{{ example://item/password }}"] }),
    ]));
    let values = ask(&engine, request.clone(), &cancel, &|_: Duration| {}).expect("approved");
    let filled = render(template, "example", &refs, &values).expect("rendered");
    assert_eq!(filled.as_str(), "a {{ example://item/password }} b");

    let engine = Scripted(RefCell::new(vec![
        json!({ "request": "2", "expires_in": 30 }),
        json!({ "state": "denied" }),
    ]));
    let denied = ask(&engine, request, &cancel, &|_: Duration| {});
    assert_eq!(denied.err(), Some(OwnerError::Denied));

    let commands = [Command {
        name: "read",
        summary: "print one field",
    }];
    assert!(completions(Shell::Zsh, "example", &commands).contains("read:print one field"));
    println!("rightkit-vault-cli registry consumer: ok");
}

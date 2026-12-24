//! A start that must not go on: the app cannot keep a record it has to keep (feature `start-refusal`). The
//! person is told in a blocking error dialog and the process exits when it is closed.

use tauri::{AppHandle, Runtime};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

/// What the person is told, and the code the process exits with.
#[derive(Clone, Copy, Debug)]
pub struct Refusal {
    pub title: &'static str,
    pub message: &'static str,
    pub exit_code: i32,
}

fn settle<E>(outcome: Result<(), E>, note: impl FnOnce(E), refuse: impl FnOnce()) -> bool {
    match outcome {
        Ok(()) => true,
        Err(error) => {
            note(error);
            refuse();
            false
        }
    }
}

/// `true` when `outcome` succeeded. Otherwise `note` hears the error, the refusal is shown and the
/// caller returns from `setup` at once, so that nothing else starts. The dialog plugin must be
/// registered.
#[must_use]
pub fn admit<R: Runtime, E>(
    app: &AppHandle<R>,
    outcome: Result<(), E>,
    refusal: &Refusal,
    note: impl FnOnce(E),
) -> bool {
    let Refusal {
        title,
        message,
        exit_code,
    } = *refusal;
    settle(outcome, note, || {
        app.dialog()
            .message(message)
            .title(title)
            .kind(MessageDialogKind::Error)
            .show(move |_| std::process::exit(exit_code));
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn only_a_failed_start_is_noted_and_then_refused() {
        let order = RefCell::new(Vec::new());
        let run = |outcome: Result<(), &'static str>| {
            settle(
                outcome,
                |error| order.borrow_mut().push(error),
                || order.borrow_mut().push("refused"),
            )
        };
        assert!(run(Ok(())));
        assert!(order.borrow().is_empty());
        assert!(!run(Err("no record")));
        assert_eq!(*order.borrow(), ["no record", "refused"]);
    }
}

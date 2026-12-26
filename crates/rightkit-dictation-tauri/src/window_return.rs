//! Pasting again from the app's own window: it gets out of the way first.

use std::future::Future;
use std::time::Duration;

use rightkit_transcript_library::delivery::DeliveryRecord;

use crate::dictation_control::repaste_after_focus_returns;
use crate::shell::Shell;

async fn after_leaving<T, Pasted>(
    leave: impl FnOnce() -> Result<(), String>,
    paste: impl FnOnce() -> Pasted,
) -> Result<T, String>
where
    Pasted: Future<Output = Result<T, String>>,
{
    leave().map_err(|err| format!("return to the previous app: {err}"))?;
    paste().await
}

/// Minimise `window`, give the previous application `settle` to take the focus back, then paste
/// the last delivery into it. A window that cannot be put away pastes nothing.
pub async fn repaste_from_window<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    shell: impl FnOnce() -> Shell + Send + 'static,
    settle: Duration,
) -> Result<DeliveryRecord, String> {
    after_leaving(
        || window.minimize().map_err(|err| err.to_string()),
        || async move {
            tauri::async_runtime::spawn_blocking(move || {
                repaste_after_focus_returns(shell().as_ref(), settle)
            })
            .await
            .map_err(|err| format!("join repaste_last_delivery: {err}"))?
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    fn ready<F: Future>(future: F) -> F::Output {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("the steps of this test never wait"),
        }
    }

    #[test]
    fn nothing_is_pasted_until_the_window_has_left() {
        let order = RefCell::new(Vec::new());
        let run = |leaves: bool| {
            ready(after_leaving(
                || {
                    order.borrow_mut().push("leave");
                    leaves.then_some(()).ok_or_else(|| "stuck".to_string())
                },
                || {
                    order.borrow_mut().push("paste");
                    async { Ok(()) }
                },
            ))
        };
        assert_eq!(run(true), Ok(()));
        assert_eq!(*order.borrow(), ["leave", "paste"]);
        order.borrow_mut().clear();
        assert_eq!(
            run(false),
            Err("return to the previous app: stuck".to_string())
        );
        assert_eq!(*order.borrow(), ["leave"]);
    }
}

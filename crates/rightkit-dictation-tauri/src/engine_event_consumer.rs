use std::sync::{mpsc, Arc, Mutex};

/// Spawn a consumer without moving receiver ownership into a closure until
/// the OS accepts the thread. A failed spawn returns receiver for retry.
pub fn spawn_receiver_consumer<T, F, S>(
    receiver: mpsc::Receiver<T>,
    consume: F,
    spawn: S,
) -> Result<(), (String, mpsc::Receiver<T>)>
where
    T: Send + 'static,
    F: FnOnce(mpsc::Receiver<T>) + Send + 'static,
    S: FnOnce(Box<dyn FnOnce() + Send>) -> Result<(), String>,
{
    let holder = Arc::new(Mutex::new(Some(receiver)));
    let thread_holder = Arc::clone(&holder);
    let job = Box::new(move || {
        let receiver = thread_holder
            .lock()
            .ok()
            .and_then(|mut receiver| receiver.take());
        if let Some(receiver) = receiver {
            consume(receiver);
        }
    });
    match spawn(job) {
        Ok(()) => Ok(()),
        Err(error) => {
            let receiver = holder
                .lock()
                .ok()
                .and_then(|mut receiver| receiver.take())
                .expect("failed thread spawn must retain event receiver");
            Err((error, receiver))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_spawn_then_retry_delivers_engine_event() {
        let (tx, receiver) = mpsc::channel();
        tx.send("retry-session".to_string())
            .expect("queue event before failed spawn");
        let first = spawn_receiver_consumer(
            receiver,
            |_receiver| unreachable!("injected spawn failure must not run consumer"),
            |_job| Err("injected spawn failure".to_string()),
        )
        .expect_err("injected spawn must fail");

        let (delivered, done) = mpsc::channel();
        spawn_receiver_consumer(
            first.1,
            move |receiver| {
                if let Ok(event) = receiver.recv() {
                    let _ = delivered.send(event);
                }
            },
            |job| {
                std::thread::Builder::new()
                    .name("engine-event-consumer-test".to_string())
                    .spawn(job)
                    .map(|_| ())
                    .map_err(|err| err.to_string())
            },
        )
        .expect("retry spawn must succeed");

        assert_eq!(done.recv().expect("event delivered"), "retry-session");
    }
}

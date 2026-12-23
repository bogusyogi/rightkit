use super::*;

#[test]
fn promised_receipt_ignores_reads_before_post_marker() {
    let before_post = Instant::now();
    let posted = before_post + Duration::from_millis(1);
    let state = PromisedPasteboardState {
        posted_at: Some(posted),
        receipts: vec![before_post, posted + Duration::from_millis(1)],
        ownership_lost: false,
    };
    let valid: Vec<_> = state.valid_receipts().copied().collect();
    assert_eq!(valid.len(), 1);
    assert_eq!(valid[0], posted + Duration::from_millis(1));
}

#[test]
fn promised_receipt_wait_times_out_without_post_read() {
    let state = Arc::new((Mutex::new(PromisedPasteboardState::new()), Condvar::new()));
    let promised = PromisedPasteboard {
        state,
        change_count: 1,
        provider: None,
    };
    promised.mark_posted();
    let receipt = promised.wait_for_receipt(Duration::from_millis(1));
    assert_eq!(receipt, PasteboardReceipt::default());
}

#[test]
fn promised_receipt_wait_wakes_on_post_read() {
    let state = Arc::new((Mutex::new(PromisedPasteboardState::new()), Condvar::new()));
    let promised = PromisedPasteboard {
        state: state.clone(),
        change_count: 1,
        provider: None,
    };
    promised.mark_posted();
    std::thread::spawn(move || {
        let (lock, wake) = &*state;
        let mut state = lock.lock().unwrap();
        state.receipts.push(Instant::now());
        wake.notify_all();
    });
    assert!(promised
        .wait_for_receipt(Duration::from_millis(100))
        .observed());
}

#[test]
fn clipboard_transaction_lease_serializes_internal_owners() {
    let first = acquire_clipboard_transaction();
    let acquired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let acquired_by_second = acquired.clone();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let second = std::thread::spawn(move || {
        started_tx.send(()).expect("lease worker must start");
        let _lease = acquire_clipboard_transaction();
        acquired_by_second.store(true, std::sync::atomic::Ordering::Release);
    });

    started_rx
        .recv_timeout(Duration::from_millis(100))
        .expect("lease worker must reach lock");
    std::thread::yield_now();
    assert!(!acquired.load(std::sync::atomic::Ordering::Acquire));
    drop(first);
    second.join().expect("clipboard lease worker must finish");
    assert!(acquired.load(std::sync::atomic::Ordering::Acquire));
}

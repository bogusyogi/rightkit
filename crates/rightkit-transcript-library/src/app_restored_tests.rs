//! Delivery, history and URL-host contracts.

use crate::delivery::{
    DeliveryId, DeliveryOutcome, DeliveryRecord, ForegroundTarget, TargetSnapshot,
};

fn test_target() -> TargetSnapshot {
    TargetSnapshot {
        process_id: Some(1),
        process_name: Some("test-target".to_string()),
        window_title: Some("Test Target".to_string()),
        window_handle: Some(1),
        focused_control_handle: Some(2),
        foreground_target: Some(ForegroundTarget::WindowHandle { handle: 1 }),
        focused_text_input: Some(true),
        is_elevated: Some(false),
        stop_continuity: None,
        exe_path: None,
    }
}

fn record(delivery_id: DeliveryId, transcript: &str, outcome: DeliveryOutcome) -> DeliveryRecord {
    DeliveryRecord::new(
        delivery_id.into_string(),
        transcript,
        outcome,
        test_target(),
    )
}

mod history {
    use super::record;
    use crate::delivery::{DeliveryId, DeliveryOutcome, DeliveryRecord};
    use crate::history::*;

    fn rec(id: &str) -> DeliveryRecord {
        record(DeliveryId::new(id), "t", DeliveryOutcome::Pasted)
    }

    #[test]
    fn memory_store_push_is_newest_first_and_delete_works() {
        let mut s = MemoryHistoryStore::default();
        s.push(rec("a")).unwrap();
        s.push(rec("b")).unwrap();
        assert_eq!(s.recent()[0].delivery_id, "b");
        assert!(s.delete("a").unwrap());
        assert!(!s.delete("a").unwrap());
        assert_eq!(s.recent().len(), 1);
    }

    #[test]
    fn memory_store_updates_transcript_by_id() {
        let mut s = MemoryHistoryStore::default();
        s.push(rec("a")).unwrap();
        assert!(s.update_transcript("a", "fixed".into()).unwrap());
        assert_eq!(s.recent()[0].transcript, "fixed");
        assert!(!s.update_transcript("missing", "x".into()).unwrap());
    }

    #[test]
    fn trim_caps_at_max() {
        let mut v: Vec<DeliveryRecord> = (0..MAX_HISTORY_ITEMS + 50)
            .map(|i| rec(&format!("id-{i}")))
            .collect();
        trim_records(&mut v);
        assert_eq!(v.len(), MAX_HISTORY_ITEMS);
    }

    #[test]
    fn migration_verified_uses_distinct_ids() {
        let records = vec![rec("dup"), rec("dup"), rec("unique")];
        // 2 distinct ids → DB should have 2 rows (INSERT OR IGNORE collapsed the dup).
        assert!(migration_verified(&records, 2));
        // Fewer rows than distinct → a record failed to migrate → keep .bak.
        assert!(!migration_verified(&records, 1));
        // Negative (query failed) → never safe to shred.
        assert!(!migration_verified(&records, -1));
    }

    #[test]
    fn dictations_tab_hides_cancelled_and_cancelled_tab_shows_only_cancelled() {
        let mut store = MemoryHistoryStore::default();
        let mut cancelled = rec("cancelled-1");
        cancelled.outcome = DeliveryOutcome::Cancelled;
        store.push(cancelled).unwrap();
        store.push(rec("delivered-1")).unwrap();

        // Dictations tab (default): cancelled hidden.
        let dictations = store.query(&HistoryQuery::default()).unwrap();
        assert_eq!(
            dictations.total, 1,
            "cancelled record must be hidden by default"
        );
        assert_eq!(dictations.items[0].delivery_id, "delivered-1");

        // Cancelled tab: ONLY the cancelled record (not the delivered one) — this
        // is the fix for the "50 of 59" count bug: the count must equal exactly
        // the rows shown, so the tab is a server-side exclusive scope.
        let cancelled_tab = store
            .query(&HistoryQuery {
                filter: HistoryFilter {
                    cancelled_only: true,
                    ..HistoryFilter::default()
                },
                ..HistoryQuery::default()
            })
            .unwrap();
        assert_eq!(cancelled_tab.total, 1, "cancelled tab shows only cancelled");
        assert_eq!(cancelled_tab.items[0].delivery_id, "cancelled-1");

        // Bulk delete respects the same default: an empty (match-all) filter
        // must not sweep up cancelled records.
        let deleted = store.delete_matching(&HistoryFilter::default()).unwrap();
        assert_eq!(deleted, 1, "default filtered delete must skip cancelled");
        assert_eq!(store.recent().len(), 1);
        assert_eq!(store.recent()[0].outcome, DeliveryOutcome::Cancelled);
    }

    #[test]
    fn draft_records_are_hidden_in_both_tabs() {
        let mut store = MemoryHistoryStore::default();
        store
            .push(DeliveryRecord::new_draft("session-1", "partial so far"))
            .unwrap();
        store.push(rec("delivered-1")).unwrap();

        // Dictations tab: draft hidden.
        let dictations = store.query(&HistoryQuery::default()).unwrap();
        assert_eq!(dictations.total, 1, "draft hidden on the dictations tab");
        assert_eq!(dictations.items[0].delivery_id, "delivered-1");

        // Cancelled tab: drafts are internal crash-recovery snapshots, never a
        // user-visible outcome (a real crash sweeps them to Cancelled first), so
        // a raw draft never surfaces here either.
        let cancelled_tab = store
            .query(&HistoryQuery {
                filter: HistoryFilter {
                    cancelled_only: true,
                    ..HistoryFilter::default()
                },
                ..HistoryQuery::default()
            })
            .unwrap();
        assert_eq!(
            cancelled_tab.total, 0,
            "raw draft never surfaces on the cancelled tab"
        );

        let deleted = store.delete_matching(&HistoryFilter::default()).unwrap();
        assert_eq!(deleted, 1, "default filtered delete must skip the draft");
        assert_eq!(store.recent().len(), 1);
        assert_eq!(store.recent()[0].outcome, DeliveryOutcome::Draft);
    }

    #[test]
    fn upsert_draft_replaces_the_same_session_row_instead_of_accumulating() {
        let mut store = MemoryHistoryStore::default();
        store
            .upsert_draft("session-1", "hello".to_string())
            .unwrap();
        store
            .upsert_draft("session-1", "hello world".to_string())
            .unwrap();
        store
            .upsert_draft("session-1", "hello world done".to_string())
            .unwrap();

        // Drafts don't surface through any tab filter, so inspect raw rows.
        let rows = store.recent();
        assert_eq!(
            rows.len(),
            1,
            "repeated upsert_draft must not accumulate rows"
        );
        assert_eq!(rows[0].transcript, "hello world done");
        assert_eq!(rows[0].outcome, DeliveryOutcome::Draft);
    }

    #[test]
    fn upsert_draft_for_two_sessions_keeps_two_separate_rows() {
        let mut store = MemoryHistoryStore::default();
        store
            .upsert_draft("session-1", "first session".to_string())
            .unwrap();
        store
            .upsert_draft("session-2", "second session".to_string())
            .unwrap();

        assert_eq!(store.recent().len(), 2);
    }

    #[test]
    fn retention_cutoff_supports_locked_options_and_saturates() {
        const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
        let now = 400 * DAY_MS;
        assert_eq!(HistoryRetention::Forever.cutoff_ms(now), None);
        assert_eq!(
            HistoryRetention::SevenDays.cutoff_ms(now),
            Some(393 * DAY_MS)
        );
        assert_eq!(
            HistoryRetention::ThirtyDays.cutoff_ms(now),
            Some(370 * DAY_MS)
        );
        assert_eq!(
            HistoryRetention::NinetyDays.cutoff_ms(now),
            Some(310 * DAY_MS)
        );
        assert_eq!(HistoryRetention::OneYear.cutoff_ms(now), Some(35 * DAY_MS));
        assert_eq!(HistoryRetention::OneYear.cutoff_ms(DAY_MS), Some(0));
    }

    #[test]
    fn memory_query_paginates_and_bulk_delete_matches_filter() {
        let mut store = MemoryHistoryStore::default();
        for (id, text, timestamp) in [
            ("a", "alpha project", 1_000),
            ("b", "beta project", 2_000),
            ("c", "alpha follow-up", 3_000),
        ] {
            let mut record = rec(id);
            record.transcript = text.to_string();
            record.delivered_at_ms = timestamp;
            store.push(record).unwrap();
        }

        let query = HistoryQuery {
            filter: HistoryFilter {
                search: "alpha".to_string(),
                ..HistoryFilter::default()
            },
            offset: 1,
            limit: 1,
        };
        let page = store.query(&query).unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].delivery_id, "a");
        assert!(!page.has_more);

        let deleted = store.delete_matching(&query.filter).unwrap();
        assert_eq!(deleted, 2);
        assert_eq!(store.recent().len(), 1);
        assert_eq!(store.recent()[0].delivery_id, "b");
    }

    fn cloud_synced(id: &str, device: &str) -> DeliveryRecord {
        let mut record = rec(id);
        record.source = Some(crate::delivery::DeliverySource::CloudSync {
            device: device.to_string(),
        });
        record
    }

    #[test]
    fn record_origin_defaults_absent_source_to_mac() {
        assert_eq!(record_origin(&rec("local")), HistoryOrigin::Mac);
    }

    #[test]
    fn record_origin_reads_cloud_sync_device_case_insensitively() {
        assert_eq!(
            record_origin(&cloud_synced("a", "iPhone")),
            HistoryOrigin::IPhone
        );
        assert_eq!(
            record_origin(&cloud_synced("b", "WATCH")),
            HistoryOrigin::Watch
        );
        assert_eq!(record_origin(&cloud_synced("c", "Mac")), HistoryOrigin::Mac);
        // Unknown/future provenance fails closed instead of granting this Mac
        // mutation authority over a record it may not own.
        assert_eq!(
            record_origin(&cloud_synced("d", "unknown-thing")),
            HistoryOrigin::Unknown
        );
    }

    #[test]
    fn delete_scoped_rejects_foreign_origin_and_deletes_local() {
        let mut store = MemoryHistoryStore::default();
        store.push(rec("mac-1")).unwrap();
        store.push(cloud_synced("iphone-1", "iPhone")).unwrap();

        //: Mac may delete/tombstone ONLY Mac-origin rows.
        let rejected = store
            .delete_scoped("iphone-1", MAC_DELETE_AUTHORITY)
            .unwrap();
        assert_eq!(rejected, ScopedDeleteOutcome::Rejected);
        assert!(
            store.find("iphone-1").is_some(),
            "a rejected scoped delete must not remove the foreign row"
        );

        let deleted = store.delete_scoped("mac-1", MAC_DELETE_AUTHORITY).unwrap();
        assert_eq!(deleted, ScopedDeleteOutcome::Deleted);
        assert!(store.find("mac-1").is_none());

        let missing = store
            .delete_scoped("does-not-exist", MAC_DELETE_AUTHORITY)
            .unwrap();
        assert_eq!(missing, ScopedDeleteOutcome::NotFound);
    }

    #[test]
    fn update_scoped_rejects_foreign_origin_and_updates_local() {
        let mut store = MemoryHistoryStore::default();
        store.push(rec("mac-1")).unwrap();
        store.push(cloud_synced("iphone-1", "iPhone")).unwrap();

        let rejected = store
            .update_transcript_scoped("iphone-1", "must not land".into(), MAC_DELETE_AUTHORITY)
            .unwrap();
        assert_eq!(rejected, ScopedUpdateOutcome::Rejected);
        assert_ne!(store.find("iphone-1").unwrap().transcript, "must not land");

        let updated = store
            .update_transcript_scoped("mac-1", "fixed".into(), MAC_DELETE_AUTHORITY)
            .unwrap();
        assert_eq!(updated, ScopedUpdateOutcome::Updated);
        assert_eq!(store.find("mac-1").unwrap().transcript, "fixed");
    }

    #[test]
    fn delete_matching_scoped_leaves_foreign_rows_and_removes_only_local_ones() {
        let mut store = MemoryHistoryStore::default();
        store.push(rec("mac-1")).unwrap();
        store.push(rec("mac-2")).unwrap();
        store.push(cloud_synced("iphone-1", "iPhone")).unwrap();
        store.push(cloud_synced("watch-1", "Watch")).unwrap();

        // "Delete all" scoped to this Mac's authority: matches every row
        // (empty filter) but must only actually remove the two Mac-origin
        // ones — ("all locally-owned records in the current
        // source scope") + ("Foreign records stay read-only").
        let deleted = store
            .delete_matching_scoped(&HistoryFilter::default(), MAC_DELETE_AUTHORITY)
            .unwrap();
        assert_eq!(deleted, 2, "only the two Mac-origin rows are deleted");
        assert_eq!(
            store.recent().len(),
            2,
            "the two foreign rows survive untouched"
        );
        assert!(store.find("iphone-1").is_some());
        assert!(store.find("watch-1").is_some());
        assert!(store.find("mac-1").is_none());
        assert!(store.find("mac-2").is_none());
    }

    #[test]
    fn delete_matching_scoped_with_no_allowed_origins_deletes_nothing() {
        let mut store = MemoryHistoryStore::default();
        store.push(rec("mac-1")).unwrap();
        // Watch-side stores publish no tombstones at all;
        // modeled here as an empty allowed-origins slice — nothing is ever
        // authorized, so nothing is ever deleted, no matter how broad the
        // filter is.
        let deleted = store
            .delete_matching_scoped(&HistoryFilter::default(), &[])
            .unwrap();
        assert_eq!(deleted, 0);
        assert_eq!(store.recent().len(), 1);
    }
}

mod paste_outcome {
    use crate::delivery::{
        paste_outcome, paste_restore_quiet_remaining, terminal_paste_has_no_confirm_channel,
        CopyFallbackReason,
    };

    #[test]
    fn receipt_alone_is_success() {
        assert!(paste_outcome(true, true, false, false).is_ok());
    }

    #[test]
    fn event_plus_readback_without_receipt_is_success() {
        assert!(paste_outcome(true, false, true, true).is_ok());
    }

    #[test]
    fn readback_without_target_event_or_receipt_is_unconfirmed() {
        assert_eq!(
            paste_outcome(true, false, false, true),
            Err(CopyFallbackReason::Other(
                "paste_receipt_unconfirmed".to_string()
            ))
        );
    }

    #[test]
    fn no_receipt_no_readback_is_unconfirmed() {
        assert!(paste_outcome(true, false, true, false).is_err());
    }

    #[test]
    fn terminal_without_baseline_has_no_confirm_channel() {
        assert!(terminal_paste_has_no_confirm_channel(true, false));
    }

    #[test]
    fn terminal_with_baseline_keeps_its_readback_channel() {
        assert!(!terminal_paste_has_no_confirm_channel(true, true));
    }

    #[test]
    fn non_terminal_targets_never_get_the_unknown_outcome() {
        assert!(!terminal_paste_has_no_confirm_channel(false, false));
        assert!(!terminal_paste_has_no_confirm_channel(false, true));
    }

    #[test]
    fn no_channel_rule_never_overrides_a_failed_keystroke() {
        // The unknown outcome is only consulted after a keystroke was sent.
        assert_eq!(
            paste_outcome(false, false, true, false),
            Err(CopyFallbackReason::PasteFailed)
        );
    }

    #[test]
    fn unsent_keystroke_never_succeeds() {
        assert_eq!(
            paste_outcome(false, true, true, true),
            Err(CopyFallbackReason::PasteFailed)
        );
    }

    #[test]
    fn quiet_window_counts_from_last_receipt() {
        let now = std::time::Instant::now();
        assert_eq!(
            paste_restore_quiet_remaining(None, now),
            std::time::Duration::ZERO
        );
        let rem = paste_restore_quiet_remaining(Some(now), now);
        assert_eq!(rem, std::time::Duration::from_millis(200));
        let later = now + std::time::Duration::from_millis(500);
        assert_eq!(
            paste_restore_quiet_remaining(Some(now), later),
            std::time::Duration::ZERO
        );
    }
}

mod replacement_editor {
    use crate::delivery::replacement_editor_may_receive as ok;

    #[test]
    fn only_the_same_place_with_the_same_text_may_replace_the_original() {
        assert!(ok(true, Some(7), Some(7), Some(false)));
        assert!(!ok(false, Some(7), Some(7), Some(false))); // other app or window
        assert!(!ok(true, Some(7), Some(8), Some(false))); // different text
        assert!(!ok(true, Some(7), None, Some(false))); // unreadable candidate
        assert!(!ok(true, None, None, Some(false))); // nothing captured at start
        assert!(!ok(true, Some(7), Some(7), Some(true))); // secure field
        assert!(!ok(true, Some(7), Some(7), None)); // secure state unknown
    }

    #[test]
    fn bound_editor_read_failure_is_not_content_change_or_permission_to_paste() {
        use crate::delivery::{editor_content_status as status, EditorContentStatus::*};
        assert_eq!(status(Some(7), None, false), Unreadable);
        assert_eq!(status(None, None, false), MissingBaseline);
        assert_eq!(status(Some(7), Some(8), false), Changed);
        assert_eq!(status(Some(7), Some(7), false), Unchanged);
        // Destruction always wins, including a stale successful text read.
        assert_eq!(status(Some(7), Some(7), true), Destroyed);
        assert_eq!(status(Some(7), None, true), Destroyed);
    }
}

mod delivery {
    use super::{record as delivery_record, test_target};
    use crate::delivery::*;

    /// The regression this function exists for: the same phrase dictated
    /// twice into one field. Presence-based confirmation returned true here
    /// before the paste had been processed at all.
    #[test]
    fn repeated_phrase_is_not_confirmed_until_the_count_actually_increases() {
        let transcript = "thanks";
        // Second dictation, paste not yet processed: the field still holds
        // only the first "thanks". Presence would say yes; attribution says no.
        assert!(!insertion_attributable("thanks", "thanks", transcript));
        // Paste processed: one more occurrence than before.
        assert!(insertion_attributable(
            "thanks",
            "thanks thanks",
            transcript
        ));
        // A third identical paste is still attributable on its own delta.
        assert!(insertion_attributable(
            "thanks thanks",
            "thanks thanks thanks",
            transcript
        ));
    }

    #[test]
    fn text_already_present_in_an_untouched_field_is_never_confirmed() {
        assert!(!insertion_attributable(
            "please send the report",
            "please send the report",
            "send the report"
        ));
    }

    #[test]
    fn insertion_into_an_empty_field_is_confirmed() {
        assert!(insertion_attributable("", "hello world", "hello world"));
    }

    #[test]
    fn a_change_that_did_not_add_the_transcript_is_not_confirmed() {
        // The user typed while we waited; the field changed but our text
        // never arrived. Failing closed keeps the transcript recoverable.
        assert!(!insertion_attributable("abc", "abcd", "hello"));
    }

    #[test]
    fn a_mangled_insertion_is_not_confirmed() {
        // Autocorrect ate part of it: the count did not rise by one, so we
        // refuse to call it consumed rather than press Enter on the mangling.
        assert!(!insertion_attributable("", "helo world", "hello world"));
    }

    #[test]
    fn an_empty_or_whitespace_transcript_is_never_confirmed() {
        assert!(!insertion_attributable("a", "ab", ""));
        assert!(!insertion_attributable("a", "ab", "   "));
    }

    #[test]
    fn generated_delivery_ids_share_a_process_global_monotonic_sequence() {
        let first = next_delivery_id(0);
        let second = next_delivery_id(0);
        assert_ne!(first, second);
        assert!(first.starts_with(&format!("delivery-{}-", std::process::id())));
        let first_sequence = first.rsplit_once('-').unwrap().1.parse::<u64>().unwrap();
        let second_sequence = second.rsplit_once('-').unwrap().1.parse::<u64>().unwrap();
        assert_eq!(second_sequence, first_sequence + 1);
    }

    #[test]
    fn method_tracks_outcome() {
        assert_eq!(
            method_for_outcome(&DeliveryOutcome::Pasted),
            DeliveryMethod::ClipboardThenPaste
        );
        assert_eq!(
            method_for_outcome(&DeliveryOutcome::PasteSentUnconfirmed {
                reason: "readback_unavailable".into(),
            }),
            DeliveryMethod::ClipboardThenPasteUnconfirmed
        );
        assert_eq!(
            method_for_outcome(&DeliveryOutcome::CopiedFallback {
                reason: CopyFallbackReason::PasteFailed
            }),
            DeliveryMethod::ClipboardOnly
        );
        assert_eq!(
            method_for_outcome(&DeliveryOutcome::Error {
                code: "E".into(),
                message: "m".into()
            }),
            DeliveryMethod::None
        );
        assert_eq!(
            method_for_outcome(&DeliveryOutcome::Cancelled),
            DeliveryMethod::None
        );
        assert_eq!(
            method_for_outcome(&DeliveryOutcome::Draft),
            DeliveryMethod::None
        );
    }

    #[test]
    fn draft_delivery_id_is_deterministic_per_session() {
        assert_eq!(
            draft_delivery_id("session-1"),
            draft_delivery_id("session-1")
        );
        assert_ne!(
            draft_delivery_id("session-1"),
            draft_delivery_id("session-2")
        );
        assert_eq!(draft_delivery_id("session-1"), "draft-session-1");
    }

    #[test]
    fn new_draft_uses_the_deterministic_id_and_empty_target() {
        let record = DeliveryRecord::new_draft("session-1", "partial text so far");
        assert_eq!(record.delivery_id, draft_delivery_id("session-1"));
        assert_eq!(record.outcome, DeliveryOutcome::Draft);
        assert_eq!(record.transcript, "partial text so far");
        assert_eq!(record.target, TargetSnapshot::empty());

        // Rebuilding for the same session reuses the same id (upsert key).
        let second = DeliveryRecord::new_draft("session-1", "more text");
        assert_eq!(record.delivery_id, second.delivery_id);
    }

    #[test]
    fn insertion_proof_is_unconstructible_without_a_confirmed_delta() {
        assert!(InsertionProof::from_confirmed_delta(false).is_none());
        assert!(InsertionProof::from_confirmed_delta(true).is_some());
    }

    #[test]
    fn pasted_delivery_record_requires_a_proof_and_reports_pasted() {
        let proof = InsertionProof::from_confirmed_delta(true).expect("confirmed delta");
        let record = pasted_delivery_record("delivery-1", "hello world", test_target(), 12, proof);
        assert_eq!(record.outcome, DeliveryOutcome::Pasted);
        assert_eq!(record.method, DeliveryMethod::ClipboardThenPaste);
        assert_eq!(record.elapsed_ms, 12);
    }

    #[test]
    fn fallback_reason_display_is_snake_case() {
        assert_eq!(
            CopyFallbackReason::ClipboardUnavailable.to_string(),
            "clipboard_unavailable"
        );
        assert_eq!(CopyFallbackReason::Other("x".into()).to_string(), "x");
    }

    #[test]
    fn test_target_carries_explicit_foreground_identity() {
        assert_eq!(
            test_target().foreground_target,
            Some(ForegroundTarget::WindowHandle { handle: 1 })
        );
    }

    #[test]
    fn stable_target_identity_requires_matching_field_or_foreground_target() {
        let target = test_target();
        assert!(target.same_stable_target(&target));

        let mut other_field = target.clone();
        other_field.focused_control_handle = Some(3);
        assert!(!target.same_stable_target(&other_field));

        let mut unknown = target.clone();
        unknown.focused_control_handle = None;
        assert!(!target.same_stable_target(&unknown));

        let mut no_identity = target.clone();
        no_identity.focused_control_handle = None;
        no_identity.foreground_target = None;
        assert!(!no_identity.same_stable_target(&no_identity));

        let mut window_only = target.clone();
        window_only.focused_control_handle = None;
        window_only.foreground_target = Some(ForegroundTarget::WindowHandle { handle: 1 });
        assert!(window_only.same_stable_target(&window_only));

        let mut other_window = window_only.clone();
        other_window.foreground_target = Some(ForegroundTarget::WindowHandle { handle: 2 });
        assert!(!window_only.same_stable_target(&other_window));
    }

    #[test]
    fn target_snapshot_deserializes_without_foreground_identity() {
        let snapshot: TargetSnapshot = serde_json::from_str(
            r#"{
                    "process_id": 42,
                    "process_name": "LegacyApp",
                    "window_title": "Legacy Window",
                    "window_handle": 1001,
                    "is_elevated": false
                }"#,
        )
        .expect("legacy target snapshot should remain readable");

        assert_eq!(snapshot.process_id, Some(42));
        assert_eq!(snapshot.window_handle, Some(1001));
        assert_eq!(snapshot.focused_control_handle, None);
        assert_eq!(snapshot.foreground_target, None);
        assert_eq!(snapshot.focused_text_input, None);
    }

    #[test]
    fn delivery_record_serializes_named_step_timings_and_reads_legacy_records() {
        let timing = DeliveryTimings::new(42)
            .with_step("clipboard_write", 3)
            .with_step("paste_keystroke", 4)
            .with_step("clipboard_cleanup", 5);
        let record = delivery_record(
            DeliveryId::new("delivery-with-timing"),
            "hello",
            DeliveryOutcome::Pasted,
        )
        .with_delivery_timing(timing);

        let serialized = serde_json::to_value(&record).expect("record serializes");
        assert_eq!(serialized["delivery_timing"]["total_ms"], 42);
        assert_eq!(
            serialized["delivery_timing"]["steps"][1]["name"],
            "paste_keystroke"
        );
        assert_eq!(serialized["delivery_timing"]["steps"][2]["elapsed_ms"], 5);

        let legacy: DeliveryRecord = serde_json::from_str(
            r#"{
                    "delivery_id": "legacy",
                    "transcript": "old",
                    "outcome": { "kind": "pasted" },
                    "method": "clipboard_then_paste",
                    "elapsed_ms": 9,
                    "target": {
                        "process_id": 42,
                        "process_name": "LegacyApp",
                        "window_title": "Legacy Window",
                        "window_handle": 1001,
                        "is_elevated": false
                    },
                    "delivered_at_ms": 100
                }"#,
        )
        .expect("legacy delivery record should still deserialize");
        assert_eq!(legacy.delivery_timing, None);
    }

    #[test]
    fn start_capture_binds_only_to_the_editor_named_at_the_hotkey() {
        // A: the hotkey proof names editor 10 and the pin is editor 10.
        assert!(start_capture_may_bind(true, Some(10), 10));
        // A -> B inside the same window: the pin found later is editor 20.
        assert!(!start_capture_may_bind(true, Some(10), 20));
        // The hotkey proof had NO editor identity: whichever editor appears
        // later (A or B) must not become context or the bound destination.
        assert!(!start_capture_may_bind(true, None, 10));
        assert!(!start_capture_may_bind(true, None, 20));
        // A proof acquired after the hotkey never binds, even if it names the pin.
        assert!(!start_capture_may_bind(false, Some(20), 20));
    }

    #[test]
    fn a_container_proof_binds_only_with_a_hotkey_proof_that_names_an_editor() {
        // Chromium: proof names the render-host container (7), pin is the inner editor (0).
        assert!(start_capture_may_bind_via_container(true, Some(7), 0, true));
        assert!(!start_capture_may_bind_via_container(
            true,
            Some(7),
            0,
            false
        ));
        // No editor in the proof, or a late proof: the container claim is moot.
        assert!(!start_capture_may_bind_via_container(true, None, 0, true));
        assert!(!start_capture_may_bind_via_container(
            false,
            Some(7),
            0,
            true
        ));
        // Direct match still works without a container claim.
        assert!(start_capture_may_bind_via_container(
            true,
            Some(7),
            7,
            false
        ));
    }

    #[test]
    fn a_plain_page_document_never_binds_under_a_web_area() {
        assert!(web_area_editor_is_bindable(Some(false), true, true, false));
        assert!(web_area_editor_is_bindable(Some(false), true, false, true));
        // Page-level Document: focusable, readable, but no writable edit target.
        assert!(!web_area_editor_is_bindable(
            Some(false),
            true,
            false,
            false
        ));
        assert!(!web_area_editor_is_bindable(Some(false), false, true, true));
        assert!(!web_area_editor_is_bindable(Some(true), true, true, true));
        assert!(!web_area_editor_is_bindable(None, true, true, true));
    }

    #[test]
    fn unbound_stop_recovery_needs_the_same_nonsecure_continuous_editor() {
        let ok = |place, before, after, elem, secure, edit| {
            unbound_stop_editor_is_safe(place, before, after, elem, secure, edit)
        };
        assert!(ok(true, true, true, false, Some(true), Some(true)));
        assert!(ok(true, true, true, true, Some(true), None));
        assert!(!ok(false, true, true, true, Some(true), Some(true)));
        assert!(!ok(true, false, true, true, Some(true), Some(true)));
        assert!(!ok(true, true, false, true, Some(true), Some(true)));
        assert!(!ok(true, true, true, true, Some(false), Some(true)));
        assert!(!ok(true, true, true, true, None, Some(true)));
        assert!(!ok(true, true, true, true, Some(true), Some(false)));
        assert!(!ok(true, true, true, false, Some(true), None));
    }

    #[test]
    fn leading_space_rule_is_caret_aware_and_never_doubles() {
        assert!(leading_space_needed("This is a test.", None));
        assert!(!leading_space_needed("This is a test. ", None));
        assert!(!leading_space_needed("", None));
        assert!(!leading_space_needed("say (", None));
        assert!(!leading_space_needed("line one\n", None));
        // Caret mid-text: judged at the caret, not the end of the box.
        assert!(!leading_space_needed("hello world", Some(6)));
        assert!(leading_space_needed("hello world", Some(5)));
        assert!(!leading_space_needed("hello", Some(0)));
        // UTF-16 units: the emoji is two units; caret after it.
        assert!(leading_space_needed("ok \u{1F600}", Some(5)));
        assert_eq!(with_leading_space("Please add", true), " Please add");
        assert_eq!(with_leading_space("Please add", false), "Please add");
        assert_eq!(with_leading_space(", and more", true), ", and more");
        assert_eq!(with_leading_space(" spaced", true), " spaced");
        assert_eq!(with_leading_space("", true), "");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_terminal_targets_are_recognized() {
        assert!(windows_terminal_target(
            Some("WindowsTerminal.exe"),
            None,
            None
        ));
        assert!(windows_terminal_target(
            None,
            Some("Windows PowerShell"),
            None
        ));
        assert!(windows_terminal_target(
            None,
            None,
            Some("CASCADIA_HOSTING_WINDOW_CLASS")
        ));
        assert!(!windows_terminal_target(
            Some("notepad.exe"),
            Some("Untitled - Notepad"),
            None
        ));
    }
}

mod terminal_grid_attribution_tests {
    use crate::delivery::terminal_grid_insertion_attributable as grid;

    const TRANSCRIPT: &str = "I need you to see what is wrong with delivery of paste in the terminal because it keeps failing and the popup still appears";

    /// Claude Code's input box: the transcript wraps across rows, each row starts with a border glyph.
    fn boxed(rows: &[&str]) -> String {
        let mut out = String::from("\u{256D}\u{2500}\u{2500}\u{2500}\u{256E}\n");
        for row in rows {
            out.push_str("\u{2502} ");
            out.push_str(row);
            out.push_str(" \u{2502}\n");
        }
        out.push_str("\u{2570}\u{2500}\u{2500}\u{2500}\u{256F}\n  ? for shortcuts\n");
        out
    }

    #[test]
    fn a_wrapped_bordered_paste_is_attributable() {
        let before = boxed(&[""]);
        let after = boxed(&[
            "I need you to see what is wrong with delivery of paste in the",
            "terminal because it keeps failing and the popup still",
            "appears",
        ]);
        assert!(grid(&before, &after, TRANSCRIPT));
    }

    #[test]
    fn a_wrap_inside_a_word_is_attributable() {
        let before = boxed(&[""]);
        let after = boxed(&[
            "I need you to see what is wrong with delivery of paste in the terminal because it keeps fai",
            "ling and the popup still appears",
        ]);
        assert!(grid(&before, &after, TRANSCRIPT));
    }

    #[test]
    fn an_unchanged_grid_is_not_attributable() {
        let screen = boxed(&["some earlier text"]);
        assert!(!grid(&screen, &screen, TRANSCRIPT));
    }

    #[test]
    fn a_grid_that_changed_without_the_transcript_is_not_attributable() {
        let before = boxed(&[""]);
        let after = boxed(&["a spinner redrew and nothing was pasted"]);
        assert!(!grid(&before, &after, TRANSCRIPT));
    }

    #[test]
    fn the_transcript_already_on_screen_does_not_count_twice() {
        let before = boxed(&[TRANSCRIPT]);
        let after = format!("{before}\nspinner tick");
        assert!(!grid(&before, &after, TRANSCRIPT));
    }

    #[test]
    fn a_second_copy_is_attributable() {
        let before = boxed(&[TRANSCRIPT]);
        let after = format!("{before}{}", boxed(&[TRANSCRIPT]));
        assert!(grid(&before, &after, TRANSCRIPT));
    }

    #[test]
    fn an_empty_needle_is_never_attributable() {
        assert!(!grid("a", "ab", "  \n "));
    }
}

mod target_routing {
    use super::test_target;
    use crate::delivery::{
        execute_targeted_delivery, legacy_non_windows_target_is_pasteable, target_matches_expected,
        CopyFallbackReason, ForegroundTarget, PendingStopContext, PendingStopContextLatch,
        StopOrigin, TargetSnapshot,
    };

    fn target(
        pid: u32,
        window: isize,
        control: Option<isize>,
        editable: Option<bool>,
    ) -> TargetSnapshot {
        let mut target = test_target();
        target.process_id = Some(pid);
        target.window_handle = Some(window);
        target.foreground_target = Some(ForegroundTarget::WindowHandle { handle: window });
        target.focused_control_handle = control;
        target.focused_text_input = editable;
        target
    }

    #[test]
    fn destination_is_stop_field_not_recording_start_field() {
        let recording_start = target(7, 700, Some(701), Some(true));
        let stopped = target(8, 800, Some(801), Some(true));
        let result = execute_targeted_delivery(
            Some(&stopped),
            99,
            || stopped.clone(),
            |destination, send| {
                assert!(send);
                Ok(destination)
            },
            |reason, _| Err(reason),
            true,
        );
        assert_eq!(result, Ok(stopped));
        assert_ne!(result, Ok(recording_start));
    }

    #[test]
    fn focus_change_after_stop_never_redirects_or_submits() {
        let stopped = target(7, 700, Some(701), Some(true));
        for moved in [
            target(8, 800, Some(801), Some(true)),
            target(7, 710, Some(711), Some(true)),
            target(7, 710, Some(701), Some(true)),
            target(7, 700, Some(702), Some(true)),
            target(99, 900, None, Some(false)),
        ] {
            let result = execute_targeted_delivery(
                Some(&stopped),
                99,
                || moved.clone(),
                |_, _| panic!("must not paste after focus moved"),
                |reason, destination| {
                    assert_eq!(destination, stopped);
                    reason
                },
                true,
            );
            assert_eq!(result, CopyFallbackReason::FocusChanged);
        }
    }

    #[test]
    fn missing_stop_target_never_recaptures_at_delivery() {
        let result = execute_targeted_delivery(
            None,
            99,
            || panic!("must not replace missing stop target"),
            |_, _| panic!("must not paste"),
            |reason, _| reason,
            true,
        );
        assert_eq!(result, CopyFallbackReason::FocusChanged);
    }

    #[test]
    fn stop_on_own_app_or_noneditable_field_does_not_restore_another_target() {
        for stopped in [
            target(99, 900, None, Some(false)),
            target(7, 700, Some(701), Some(false)),
        ] {
            assert_eq!(
                execute_targeted_delivery(
                    Some(&stopped),
                    99,
                    || panic!("invalid stop target"),
                    |_, _| panic!("must not paste"),
                    |reason, _| reason,
                    false,
                ),
                CopyFallbackReason::NoTextField
            );
        }
    }

    #[test]
    fn pending_stop_context_is_first_write_wins_and_reusable_after_clear() {
        let first = PendingStopContext::new("session-1", StopOrigin::Pill, vec![900]);
        let duplicate = PendingStopContext::new("session-1", StopOrigin::Generic, vec![]);
        let next = PendingStopContext::new("session-2", StopOrigin::Generic, vec![]);
        let mut latch = PendingStopContextLatch::default();

        assert!(latch.latch_first(first.clone()));
        assert!(!latch.latch_first(duplicate));
        assert_eq!(latch.as_ref(), Some(&first));

        latch.clear();
        assert!(latch.as_ref().is_none());
        assert!(latch.latch_first(next.clone()));
        assert_eq!(latch.as_ref(), Some(&next));
    }

    #[test]
    fn strict_expected_target_rejects_unknown_or_false_editability() {
        let expected = target(7, 700, Some(701), Some(true));
        let unknown = target(7, 700, Some(701), None);
        let not_editable = target(7, 700, Some(701), Some(false));

        assert!(!target_matches_expected(&unknown, &expected, true));
        assert!(!target_matches_expected(&not_editable, &expected, true));
        assert!(target_matches_expected(&unknown, &expected, false));
    }

    #[test]
    fn mac_legacy_target_without_ax_identity_remains_pasteable() {
        let mut mac_target = target(7, 700, None, None);
        mac_target.foreground_target = None;

        assert!(legacy_non_windows_target_is_pasteable(&mac_target, 99));
    }
}

mod url_host {
    use crate::net::host_of_url;

    #[test]
    fn host_of_url_strips_scheme_port_credentials_and_brackets() {
        assert_eq!(
            host_of_url("http://127.0.0.1:8787/x").as_deref(),
            Some("127.0.0.1")
        );
        assert_eq!(host_of_url("https://a.b/c?d").as_deref(), Some("a.b"));
        assert_eq!(host_of_url("https://u:p@a.b:1/c").as_deref(), Some("a.b"));
        assert_eq!(host_of_url("http://[::1]:80/").as_deref(), Some("::1"));
    }

    #[test]
    fn host_of_url_lowercases_and_refuses_text_without_a_host() {
        assert_eq!(
            host_of_url("https://API.Example.COM/openai/v1").as_deref(),
            Some("api.example.com")
        );
        assert_eq!(host_of_url("not a url"), None);
        assert_eq!(host_of_url("/only/a/path"), None);
    }
}

use super::*;

#[test]
fn a_backup_is_due_by_age_and_waits_after_a_failure() {
    let plan = Plan {
        folder: PathBuf::new(),
        every_hours: 1,
        keep: 1,
    };
    let mut record = Record::default();
    assert!(is_due(&plan, &record, 10_000));
    record.last_at = Some(10_000);
    assert!(!is_due(&plan, &record, 13_599));
    assert!(is_due(&plan, &record, 13_600));
    assert!(is_due(&plan, &record, 9_000));
    record.last_error = Some("no drive".into());
    record.tried_at = Some(13_600);
    assert!(!is_due(&plan, &record, 13_700));
    assert!(is_due(&plan, &record, 17_200));
}

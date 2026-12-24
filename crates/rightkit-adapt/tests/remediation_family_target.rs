//! The false not-found family is named `false_not_found_after_search` in the frozen catalog. A mined
//! issue of that family must still aim at context retrieval, not fall through to the default.
use rightkit_adapt::remediation::{target_for_issue_family, InterventionTarget};

#[test]
fn a_false_not_found_issue_targets_context_retrieval() {
    assert_eq!(
        target_for_issue_family("false_not_found_after_search"),
        InterventionTarget::ContextRetrieval
    );
}

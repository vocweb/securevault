use securevault::{
    settings::updates::{error_label, status_label},
    update::*,
};

#[test]
fn no_unverified_current_claim_and_errors_win_over_stale_selection() {
    let mut snapshot = UpdateSnapshot {
        status: UpdateStatus::Disabled,
        selection: None,
        ready: None,
    };
    assert_eq!(status_label(&snapshot), None);
    snapshot.selection = Some(UpdateSelection {
        same_line: UpdateOffer::Current,
        transition: None,
    });
    snapshot.status = UpdateStatus::Idle;
    assert_eq!(status_label(&snapshot), Some("up_current"));
    snapshot.status = UpdateStatus::Failed(UpdateError::Expired);
    assert_eq!(status_label(&snapshot), Some("up_verify_error"));
    snapshot.status = UpdateStatus::Checking;
    assert_eq!(status_label(&snapshot), Some("up_checking"));
}

#[test]
fn recovery_and_scope_have_actionable_safe_labels() {
    assert_eq!(error_label(&UpdateError::RecoveryRequired), "up_recovery");
    assert_eq!(error_label(&UpdateError::Scope), "up_manual");
    assert_eq!(error_label(&UpdateError::Signature), "up_verify_error");
    assert_eq!(error_label(&UpdateError::Network), "up_network_error");
}

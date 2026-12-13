//! What older and newer peers send still reads (ADR 0026): kinds, steps
//! and reasons a client does not know arrive as `other`, and replies from
//! an Agent that sends no data read with none.

use fridrive_protocol::{
    Failing, FailingKind, LeftOutKind, Next, ProblemKind, Reason, Recovered, RpcError, Status,
    StopKind,
};
use serde_json::json;

#[test]
fn kinds_and_steps_from_a_newer_agent_read_as_other() {
    let status: Status = serde_json::from_value(json!({
        "protocol": 11, "devices": 1, "files": 0, "versions": 0, "health": "stopped",
        "problems": ["new"],
        "why_incomplete": [{"kind": "something_new", "what": "new"}],
        "stopped": "new",
        "why_stopped": {"kind": "something_new", "next": {"step": "something_new", "x": 1}},
    }))
    .unwrap();
    assert_eq!(status.why_incomplete[0].kind, ProblemKind::Other);
    let stop = status.why_stopped.unwrap();
    assert_eq!(stop.kind, StopKind::Other);
    assert_eq!(stop.next, Next::Other);

    let failing: Failing =
        serde_json::from_value(json!({"since_ms": 1, "kind": "melted", "why": "it melted"}))
            .unwrap();
    assert_eq!(failing.kind, FailingKind::Other);

    let recovered: Recovered = serde_json::from_value(json!({
        "files": 0, "versions": 0, "warnings": ["new"],
        "left_out": [{"kind": "something_new", "what": "new"}],
    }))
    .unwrap();
    assert_eq!(recovered.left_out[0].kind, LeftOutKind::Other);

    let error: RpcError = serde_json::from_value(json!({
        "code": -32004, "message": "no",
        "data": {"next": {"step": "something_new"}, "reason": "x", "new_field": 1},
    }))
    .unwrap();
    assert_eq!(error.next_step(), Some(&Next::Other));
    assert_eq!(error.reason(), Reason::Other);
}

#[test]
fn replies_from_an_agent_without_data_read_with_none() {
    let failing: Failing =
        serde_json::from_value(json!({"since_ms": 1, "why": "not connected"})).unwrap();
    assert_eq!(failing.kind, FailingKind::Other);
    let status: Status = serde_json::from_value(json!({
        "protocol": 11, "devices": 1, "files": 0, "versions": 0, "health": "stopped",
        "stopped": "rolled back",
    }))
    .unwrap();
    assert!(status.why_stopped.is_none() && status.why_incomplete.is_empty());
    let error: RpcError = serde_json::from_value(json!({"code": -32004, "message": "no"})).unwrap();
    assert_eq!(error.next_step(), None);
    assert_eq!(error.reason(), Reason::Other);
    // An Agent that gave a step but no reason yet.
    let error: RpcError = serde_json::from_value(json!({
        "code": -32005, "message": "no", "data": {"next": {"step": "recover"}},
    }))
    .unwrap();
    assert_eq!(error.reason(), Reason::Other);
    assert_eq!(error.next_step(), Some(&Next::Recover));
}

#[test]
fn a_step_is_sent_as_its_name_and_data() {
    let error = RpcError::new(RpcError::INVALID_PARAMS, "no")
        .because(Reason::VaultNotRetired)
        .next(Next::RemoveDevice {
            device: "ab".into(),
        });
    assert_eq!(
        serde_json::to_value(&error).unwrap(),
        json!({"code": -32602, "message": "no",
               "data": {"reason": "vault_not_retired",
                        "next": {"step": "remove_device", "device": "ab"}}})
    );
}

/// One code covers many cases; `reason` says which, with what it is about,
/// so a client can point at the right field or offer the right fix.
#[test]
fn an_error_names_its_reason_and_what_it_is_about() {
    let error = RpcError::new(RpcError::INVALID_PARAMS, "overlaps")
        .because(Reason::OverlapsStore)
        .path("/media/disk")
        .store("ab");
    let sent = serde_json::to_value(&error).unwrap();
    assert_eq!(
        sent,
        json!({"code": -32602, "message": "overlaps",
               "data": {"reason": "overlaps_store", "path": "/media/disk", "store": "ab"}})
    );
    let read: RpcError = serde_json::from_value(sent).unwrap();
    assert_eq!(read.reason(), Reason::OverlapsStore);
    let data = read.data.unwrap();
    assert_eq!(
        data.path.as_deref(),
        Some(std::path::Path::new("/media/disk"))
    );
    assert_eq!(data.store.as_deref(), Some("ab"));
}

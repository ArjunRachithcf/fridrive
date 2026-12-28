//! What older and newer peers send still reads (ADR 0026): kinds, steps
//! and reasons a client does not know arrive as `other`, and replies from
//! an Agent that sends no data read with none.

use fridrive_protocol::{
    Cost, CostOf, DeviceList, Event, Failing, FailingKind, FileList, FileVersions, FolderList,
    Health, HeldBack, Invite, JoinAsking, JoinState, LeftOutKind, Media, Need, Next, ProblemKind,
    ProblemList, ProblemsPage, Reason, Recovered, RemoveFolder, RemoveStore, Restore, Restored,
    RpcError, Rule, SetRule, ShortFile, Skipped, SkippedKind, Status, StopKind, StoreEntry,
    StoreRemoved, SyncStatus, Unwatched, VersionsOf, Watched, method,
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

    let sync: SyncStatus =
        serde_json::from_value(json!({"device": "ab", "held_back": "for_a_new_reason"})).unwrap();
    assert_eq!(sync.held_back, Some(HeldBack::Other));
    let sync: SyncStatus = serde_json::from_value(json!({"device": "ab"})).unwrap();
    assert_eq!(sync.held_back, None);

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
fn a_status_with_a_store_kind_media_need_or_health_a_client_does_not_know_still_reads() {
    let status: Status = serde_json::from_value(json!({
        "protocol": 11, "devices": 1, "files": 0, "versions": 0, "health": "melting",
        "stores": [
            {"id": "s1", "kind": "tape", "reel": 7, "media": "tape", "offsite": true},
            {"id": "s2", "kind": "vault", "media": "device_disk"},
        ],
        "unmeetable": {"stores": 2, "media": ["device_disk", "tape"], "offsite": 1,
                       "needs": [{"devices": 2}, "calm", {"offsite": 1},
                                 {"media": {"more": 1, "of": ["tape", "cloud"]}}]},
    }))
    .unwrap();
    assert_eq!(status.health, Health::Other);
    let (tape, vault) = (&status.stores[0], &status.stores[1]);
    assert_eq!(
        (&tape.id, &tape.kind, tape.media),
        (&"s1".to_owned(), &StoreEntry::Other, Media::Other)
    );
    assert!(tape.offsite);
    assert_eq!(
        (&vault.kind, vault.media),
        (&StoreEntry::Vault, Media::DeviceDisk)
    );
    let unmeetable = status.unmeetable.unwrap();
    assert_eq!(unmeetable.media, [Media::DeviceDisk, Media::Other]);
    assert_eq!(
        unmeetable.needs,
        [
            Need::Other,
            Need::Other,
            Need::Offsite(1),
            Need::Media {
                more: 1,
                of: vec![Media::Other, Media::Cloud]
            },
        ]
    );

    let removed: StoreRemoved = serde_json::from_value(json!({
        "store": {"kind": "tape", "reel": 7}, "copies_lost": 0, "versions_lost": 0,
    }))
    .unwrap();
    assert_eq!(removed.store, StoreEntry::Other);
}

/// A list of problems cut, with how many there are, and the call that reads
/// the rest.
#[test]
fn problems_are_counted_beside_the_first_and_read_by_the_page() {
    let mut said = json!({
        "protocol": 19, "devices": 1, "files": 0, "versions": 0, "health": "incomplete",
        "events_seq": 0, "events_run": "", "trashed": 0,
        "why_incomplete": [{"kind": "cannot_record", "path": "/w/a", "what": "x"}],
        "problems_total": 6000,
    });
    let status: Status = serde_json::from_value(said.clone()).unwrap();
    assert_eq!(status.problems_total, 6000);
    assert_eq!(serde_json::to_value(&status).unwrap(), said);
    said.as_object_mut().unwrap().remove("problems_total");
    let status: Status = serde_json::from_value(said.clone()).unwrap();
    assert_eq!(status.problems_total, 0, "none from an Agent before it");
    assert_eq!(serde_json::to_value(&status).unwrap(), said);

    let said = json!({
        "event": "health_changed", "health": "incomplete",
        "why_incomplete": [{"kind": "cannot_list", "path": "/w", "what": "x"}],
        "problems_total": 51,
    });
    let event: Event = serde_json::from_value(said.clone()).unwrap();
    assert!(matches!(
        event,
        Event::HealthChanged {
            problems_total: 51,
            ..
        }
    ));
    assert_eq!(serde_json::to_value(&event).unwrap(), said);

    assert_eq!(method::PROBLEMS, "problems");
    let asked = ProblemsPage {
        after: Some("00".into()),
        limit: Some(2),
    };
    assert_eq!(
        serde_json::to_value(&asked).unwrap(),
        json!({"after": "00", "limit": 2})
    );
    let page: ProblemList = serde_json::from_value(json!({
        "problems": [{"kind": "cannot_record", "path": "/w/a", "what": "x"}], "next": "01",
    }))
    .unwrap();
    assert_eq!(page.problems[0].kind, ProblemKind::CannotRecord);
    assert_eq!(page.next.as_deref(), Some("01"));

    let error = RpcError::new(RpcError::INTERNAL, "too long").because(Reason::ReplyTooLong);
    assert_eq!(
        serde_json::to_value(error).unwrap()["data"]["reason"],
        "reply_too_long"
    );
}

#[test]
fn needs_are_sent_as_before() {
    let needs = [
        Need::Offsite(1),
        Need::Media {
            more: 2,
            of: vec![Media::Cloud],
        },
        Need::Stores(3),
    ];
    assert_eq!(
        serde_json::to_value(needs).unwrap(),
        json!([{"offsite": 1}, {"media": {"more": 2, "of": ["cloud"]}}, {"stores": 3}])
    );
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

/// Files, Versions and short Files from an Agent before ids read with an
/// empty id, and a `restore` by time is sent as such an Agent reads it.
#[test]
fn entities_without_ids_read_and_a_restore_by_time_is_sent_as_before() {
    let files: FileList = serde_json::from_value(json!({
        "files": [{"path": "/a", "size": 1, "placeholder": false}],
    }))
    .unwrap();
    assert_eq!(files.files[0].id, "");
    let versions: FileVersions = serde_json::from_value(json!({
        "path": "/a", "versions": [{"recorded_ms": 1, "size": 1, "path": "/a"}],
    }))
    .unwrap();
    assert_eq!(
        (versions.id.as_str(), versions.versions[0].id.as_str()),
        ("", "")
    );
    let short: ShortFile =
        serde_json::from_value(json!({"path": "/a", "copies": 1, "media": 1, "offsite": 0}))
            .unwrap();
    assert_eq!(short.id, "");
    let restored: Restored = serde_json::from_value(json!({
        "path": "/a", "from_ms": 1, "put_back": false, "already_newest": true,
    }))
    .unwrap();
    assert_eq!(restored.version, "");

    let by_time = Restore {
        file: "/a".into(),
        at_ms: Some(5),
        ..Restore::default()
    };
    assert_eq!(
        serde_json::to_value(by_time).unwrap(),
        json!({"file": "/a", "at_ms": 5})
    );
    let by_path = VersionsOf {
        file: "/a".into(),
        ..VersionsOf::default()
    };
    assert_eq!(
        serde_json::to_value(by_path).unwrap(),
        json!({"file": "/a"})
    );
    let get_by_path = fridrive_protocol::GetFile {
        file: "/a".into(),
        id: None,
        version: None,
        to: "/b".into(),
    };
    assert_eq!(
        serde_json::to_value(get_by_path).unwrap(),
        json!({"file": "/a", "to": "/b"})
    );
    let answered: fridrive_protocol::Answered =
        serde_json::from_value(json!({"path": "/a"})).unwrap();
    assert_eq!(answered.file, "");
    let asked: fridrive_protocol::SamePath = serde_json::from_value(json!({
        "id": "x", "path": "/a", "device": "d", "asked_ms": 1,
        "found": {"size": 1, "modified_ms": 1}, "there_first": {"size": 1, "modified_ms": 1},
    }))
    .unwrap();
    assert_eq!(asked.there_first_file, "");
}

#[test]
fn requests_to_join_carry_their_id_and_code_and_read_without_a_code() {
    let event: Event = serde_json::from_value(json!({
        "event": "join_asked", "id": "12", "device": "ab", "replaces": "cd",
    }))
    .unwrap();
    let Event::JoinAsked { asking } = event else {
        panic!("{event:?}")
    };
    assert_eq!((asking.device.as_str(), asking.code.as_str()), ("ab", ""));
    assert_eq!(asking.replaces.as_deref(), Some("cd"));
    assert!(!asking.recovered && asking.gives_up.is_empty());

    // Sent flat, as before, with the code beside the Device.
    let said = serde_json::to_value(Event::JoinAsked {
        asking: JoinAsking {
            id: "12".into(),
            device: "ab".into(),
            replaces: None,
            code: "123-456".into(),
            recovered: false,
            gives_up: Vec::new(),
            asked_ms: 1,
            until_ms: 2,
            invite: "ef".into(),
        },
    })
    .unwrap();
    assert_eq!(
        said,
        json!({"event": "join_asked", "id": "12", "device": "ab", "code": "123-456",
               "asked_ms": 1, "until_ms": 2, "invite": "ef"})
    );

    // This Device's own requests, from a newer Agent's states.
    let status: Status = serde_json::from_value(json!({
        "protocol": 11, "devices": 0, "files": 0, "versions": 0, "health": "no_library",
        "joins_out": [{"id": "1", "state": "something_new", "device": "ab", "since_ms": 1}],
    }))
    .unwrap();
    assert_eq!(status.joins_out[0].state, JoinState::Other);
    let event: Event = serde_json::from_value(json!({
        "event": "join_changed",
        "join": {"id": "1", "state": "refused", "device": "ab", "since_ms": 1,
                 "error": {"code": -32005, "message": "no", "data": {"reason": "join_refused"}}},
    }))
    .unwrap();
    let Event::JoinChanged { join } = event else {
        panic!("{event:?}")
    };
    assert_eq!(join.state, JoinState::Refused);
    assert_eq!(join.error.unwrap().reason(), Reason::JoinRefused);
    // An Agent from before lists none.
    let status: Status = serde_json::from_value(json!({
        "protocol": 11, "devices": 0, "files": 0, "versions": 0, "health": "no_library",
    }))
    .unwrap();
    assert!(status.joins_out.is_empty());
}

#[test]
fn devices_from_an_agent_before_names_read_with_none_and_details_are_left_out_when_empty() {
    let key = "ab".repeat(32);
    let older: DeviceList =
        serde_json::from_value(json!({"devices": [{"device": key, "this": true}]})).unwrap();
    let device = &older.devices[0];
    assert_eq!((&device.name, &device.platform), (&None, &None));
    assert!(device.stores.is_empty() && device.sync.is_none() && device.last_heard_ms.is_none());
    assert!(!device.name_given);
    assert_eq!((older.events_seq, older.events_run.as_str()), (0, ""));
    // Sent back, the empty details are left out.
    assert_eq!(
        serde_json::to_value(&older.devices[0]).unwrap(),
        json!({"device": key, "this": true})
    );
}

/// A Rule leaves out what the user did not give, for the Agent to fill
/// in, and the Rule's state from an Agent before the steps that meet it
/// reads with none (ADR 0026, point 14).
#[test]
fn a_rule_is_sent_without_what_was_not_given_and_reads_from_an_older_agent() {
    let asked = SetRule {
        min_copies: 2,
        media: None,
        offsite: None,
        seen: None,
    };
    let sent = serde_json::to_value(asked).unwrap();
    assert_eq!(sent, json!({"min_copies": 2}));
    // What the Agent reads it as.
    let rule: Rule = serde_json::from_value(sent).unwrap();
    assert_eq!(
        rule,
        Rule {
            min_copies: 2,
            media: 1,
            offsite: 0
        }
    );

    let status: Status = serde_json::from_value(json!({
        "protocol": 11, "devices": 1, "files": 0, "versions": 0, "health": "ok",
        "rule": {"min_copies": 2, "media": 2, "offsite": 1},
        "unmeetable": {"stores": 1, "media": ["device_disk"], "offsite": 0,
                       "needs": [{"offsite": 1}]},
    }))
    .unwrap();
    assert!(!status.rule_catching_up);
    let unmeetable = status.unmeetable.unwrap();
    assert_eq!(unmeetable.needs, vec![Need::Offsite(1)]);
    assert!(unmeetable.ways.is_empty() && unmeetable.meetable.is_none());

    // Steps that add a Store are sent by name; one a client does not know
    // reads as `other`.
    let ways: Vec<Next> = serde_json::from_value(
        json!([{"step": "add_store"}, {"step": "add_proton_store"}, {"step": "invite"},
               {"step": "add_s3_store"}]),
    )
    .unwrap();
    assert_eq!(
        ways,
        vec![
            Next::AddStore,
            Next::AddProtonStore,
            Next::Invite,
            Next::Other
        ]
    );
    let told: Event =
        serde_json::from_value(json!({"event": "rule_changed", "rule_catching_up": true})).unwrap();
    assert_eq!(
        told,
        Event::RuleChanged {
            rule: None,
            unmeetable: None,
            rule_catching_up: true
        }
    );
}

/// A path that is UTF-8 is a string, as always; one that is not is shown
/// with U+FFFD and carried as its bytes in base64, and reads back as the
/// same path, in either form, in every call that takes one (ADR 0026,
/// point 17).
#[test]
fn a_path_that_is_not_utf8_goes_as_its_bytes_beside_a_name_to_show() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::path::PathBuf;

    let restore = |file: PathBuf| Restore {
        file,
        at_ms: Some(1),
        ..Restore::default()
    };
    let plain = serde_json::to_value(restore("/w/caf\u{e9}.txt".into())).unwrap();
    assert_eq!(plain["file"], "/w/caf\u{e9}.txt");

    let latin1 = PathBuf::from(OsString::from_vec(b"/w/caf\xe9.txt".to_vec()));
    let sent = serde_json::to_value(restore(latin1.clone())).unwrap();
    assert_eq!(
        sent["file"],
        json!({"display": "/w/caf\u{FFFD}.txt", "bytes": "L3cvY2Fm6S50eHQ="})
    );
    let read: Restore = serde_json::from_value(sent).unwrap();
    assert_eq!(read.file, latin1);

    // Optional paths and lists of them go the same way.
    let error: RpcError = serde_json::from_value(json!({
        "code": -32602, "message": "m",
        "data": {"path": {"display": "/w/caf\u{FFFD}.txt", "bytes": "L3cvY2Fm6S50eHQ="}},
    }))
    .unwrap();
    assert_eq!(error.data.unwrap().path, Some(latin1.clone()));
    let recover = fridrive_protocol::Recover {
        phrase: Vec::new(),
        stores: vec![latin1.clone(), "/w/plain".into()],
        proton: Vec::new(),
    };
    let sent = serde_json::to_value(&recover).unwrap();
    assert_eq!(sent["stores"][1], "/w/plain");
    let read: fridrive_protocol::Recover = serde_json::from_value(sent).unwrap();
    assert_eq!(read.stores, recover.stores);

    // Anything else is refused, saying what a path is.
    for bad in [json!(null), json!(7), json!({"display": "x"})] {
        let bad = json!({"file": bad, "at_ms": 1});
        let refused = serde_json::from_value::<Restore>(bad).unwrap_err();
        let refused = refused.to_string();
        assert!(
            refused.contains("bytes") || refused.contains("a path"),
            "{refused}"
        );
    }

    // Bytes that are not base64 are refused, not guessed at.
    let bad = json!({"file": {"display": "x", "bytes": "not base64!"}, "at_ms": 1});
    assert!(serde_json::from_value::<Restore>(bad).is_err());

    // The object holds `bytes` and `display` alone, each once: which path
    // is acted on never hangs on which key came last, nor on a key this
    // side cannot read.
    let other = r#"{"file": {"display": "x", "bytes": "L3cvYQ==", "path": "/w/b"}, "at_ms": 1}"#;
    let refused = serde_json::from_str::<Restore>(other).unwrap_err();
    assert!(
        refused.to_string().contains("unknown field `path`"),
        "{refused}"
    );
    for twice in [
        r#"{"file": {"display": "x", "bytes": "L3cvYQ==", "bytes": "L3cvYg=="}, "at_ms": 1}"#,
        r#"{"file": {"display": "x", "display": "y", "bytes": "L3cvYQ=="}, "at_ms": 1}"#,
    ] {
        let refused = serde_json::from_str::<Restore>(twice).unwrap_err();
        assert!(refused.to_string().contains("duplicate field"), "{refused}");
    }
    let once = r#"{"file": {"bytes": "L3cvYQ==", "display": "/w/a"}, "at_ms": 1}"#;
    let read: Restore = serde_json::from_str(once).unwrap();
    assert_eq!(read.file, PathBuf::from("/w/a"));
}

#[test]
fn a_damaged_vault_alert_goes_as_its_kind_and_numbers_and_reads_without_them() {
    let alert = fridrive_protocol::Alert {
        id: "vault_damaged".into(),
        kind: fridrive_protocol::AlertKind::VaultDamaged,
        what: "Versions in this Device's Vault are damaged".into(),
        since_ms: 1,
        why: "why".into(),
        store: Some("s".into()),
        data: fridrive_protocol::AlertData {
            lost: Some(3),
            packs: Some(1),
            unmended: Some(false),
            ..Default::default()
        },
    };
    let sent = serde_json::to_value(&alert).unwrap();
    assert_eq!(sent["kind"], "vault_damaged");
    assert_eq!(
        sent["data"],
        json!({"lost": 3, "packs": 1, "unmended": false})
    );
    assert_eq!(
        serde_json::from_value::<fridrive_protocol::Alert>(sent).unwrap(),
        alert
    );
    // As a client before #201 reads it, its numbers aside.
    let older: fridrive_protocol::Alert = serde_json::from_value(json!({
        "id": "x", "kind": "vault_damaged", "what": "w", "since_ms": 1, "why": "y",
    }))
    .unwrap();
    assert_eq!(older.data, fridrive_protocol::AlertData::default());
}

#[test]
fn copies_that_cannot_be_checked_go_with_their_store_and_alert() {
    let store = json!({
        "id": "b", "kind": "local_disk", "path": "/media/b", "media": "external_disk",
    });
    let mut read: fridrive_protocol::StoreStatus = serde_json::from_value(store.clone()).unwrap();
    assert_eq!(read.unchecked, None);
    read.unchecked = Some(fridrive_protocol::Unchecked {
        copies: 3,
        since_ms: 1,
        why: "why".into(),
    });
    let sent = serde_json::to_value(&read).unwrap();
    assert_eq!(
        sent["unchecked"],
        json!({"copies": 3, "since_ms": 1, "why": "why"})
    );
    assert_eq!(
        serde_json::from_value::<fridrive_protocol::StoreStatus>(sent).unwrap(),
        read
    );
    let alert = json!({
        "id": "copies_unchecked:b", "kind": "copies_unchecked", "what": "w", "since_ms": 1,
        "why": "y", "store": "b", "data": {"unchecked": 3},
    });
    let read: fridrive_protocol::Alert = serde_json::from_value(alert.clone()).unwrap();
    assert_eq!(read.kind, fridrive_protocol::AlertKind::CopiesUnchecked);
    assert_eq!(read.data.unchecked, Some(3));
    assert_eq!(serde_json::to_value(&read).unwrap(), alert);
}

#[test]
fn files_with_no_copy_left_go_as_an_alert_with_how_many() {
    let alert = json!({
        "id": "no_copy", "kind": "no_copy", "what": "w", "since_ms": 1, "why": "y",
        "data": {"files": 3, "left_behind": 2},
    });
    let read: fridrive_protocol::Alert = serde_json::from_value(alert.clone()).unwrap();
    assert_eq!(read.kind, fridrive_protocol::AlertKind::NoCopy);
    assert_eq!((read.data.files, read.data.left_behind), (Some(3), Some(2)));
    assert_eq!(serde_json::to_value(&read).unwrap(), alert);
}

#[test]
fn a_cost_is_asked_by_what_it_is_of_and_a_step_without_one_reads() {
    let of = |of: CostOf| serde_json::to_value(of).unwrap();
    assert_eq!(of(CostOf::Device("ab".into())), json!({"device": "ab"}));
    assert_eq!(of(CostOf::Store("cd".into())), json!({"store": "cd"}));
    assert_eq!(of(CostOf::Joining("ef".into())), json!({"joining": "ef"}));
    let cost = Cost {
        copies: 3,
        versions_lost: 2,
        files_lost: 1,
        versions_unreached: 6,
        files_unreached: 5,
        files_short: 4,
        seen: "s".into(),
        ..Cost::default()
    };
    let sent = json!({
        "copies": 3, "versions_lost": 2, "files_lost": 1, "versions_unreached": 6,
        "files_unreached": 5, "files_short": 4, "seen": "s",
    });
    assert_eq!(serde_json::to_value(cost).unwrap(), sent);

    let remove: RemoveStore = serde_json::from_value(json!({"store": "/disk"})).unwrap();
    assert_eq!(remove.seen, None);
    assert_eq!(
        serde_json::to_value(remove).unwrap(),
        json!({"store": "/disk"})
    );
    let invite: Invite = serde_json::from_value(json!({"ticket": "t"})).unwrap();
    assert_eq!(invite.until_ms, 0);
}

#[test]
fn what_is_skipped_reads_from_another_agent() {
    // From an Agent before it, none is counted; of a newer kind, still read.
    let watched: Watched = serde_json::from_value(json!({"folder": "/a", "files": 2})).unwrap();
    assert_eq!(watched.skipped, 0);
    let page: Skipped =
        serde_json::from_value(json!({"entries": [{"path": "/a/b", "kind": "from_later"}]}))
            .unwrap();
    assert_eq!(page.entries[0].kind, SkippedKind::Other);
    assert_eq!(page.next, None);
}

#[test]
fn the_watched_folders_and_an_un_watching_go_with_whole_paths() {
    use std::os::unix::ffi::OsStrExt;
    let list = json!({"folders": [
        {"folder": "/a", "files": 2},
        {"folder": "/b", "files": 0, "skipped": 3, "missing": true},
    ]});
    let read: FolderList = serde_json::from_value(list.clone()).unwrap();
    assert_eq!(
        (read.folders[0].skipped, read.folders[0].missing),
        (0, false)
    );
    assert_eq!(
        (read.folders[1].skipped, read.folders[1].missing),
        (3, true)
    );
    assert_eq!(serde_json::to_value(&read).unwrap(), list);

    // One whose name is no text, as on Linux, is named by its bytes.
    let folder = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b"/caf\xe9"));
    let sent = serde_json::to_value(RemoveFolder {
        folder: folder.clone(),
    })
    .unwrap();
    assert_eq!(sent["folder"]["bytes"], "L2NhZuk=");
    assert_eq!(
        serde_json::from_value::<RemoveFolder>(sent).unwrap().folder,
        folder
    );

    let plain = json!({"folder": "/a", "files": 2});
    let read: Unwatched = serde_json::from_value(plain.clone()).unwrap();
    assert_eq!((&read.within, read.inner.len()), (&None, 0));
    assert!(!read.missing && !read.within_missing);
    assert_eq!(serde_json::to_value(&read).unwrap(), plain);
    let nested = json!({
        "folder": "/a/b", "files": 2, "missing": true, "within": "/a",
        "within_missing": true, "inner": ["/a/b/c"],
    });
    let read: Unwatched = serde_json::from_value(nested.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), nested);
    assert_eq!(
        (method::FOLDERS, method::REMOVE_FOLDER),
        ("folders", "remove_folder")
    );
    assert_eq!(
        serde_json::to_value(Reason::NoSuchFolder).unwrap(),
        "no_such_folder"
    );
}

use super::*;

fn session_report() -> LaunchProofRecord {
    let mut outcome = SessionOutcome {
        kind: SessionOutcomeKind::Clean,
        reason: super::super::outcome::SessionExitReason::CleanExit,
        failure_class: None,
        summary: String::new(),
    };
    outcome.summary = outcome.summary().to_owned();
    let mut report = LaunchProofRecord::from_session(SessionReportInput {
        session_id: uuid::Uuid::new_v4().to_string(),
        instance_id: crate::instances::model::InstanceId::new().to_string(),
        version_id: "1.21.1".into(),
        launched_at: "2026-01-01T00:00:00.000Z".into(),
        ended_at: "2026-01-01T00:00:02.000Z".into(),
        outcome,
        entries: Vec::new(),
        exit_code: Some(0),
        boot_duration_ms: Some(1000),
        logs_dropped: 0,
    });
    report.scenario.performance_mode = "vanilla".into();
    report.scenario.version_id = Some("1.21.1".into());
    report
}

#[test]
fn canonical_loader_versions_survive_reports_but_not_unstructured_logs() {
    use axial_minecraft::loaders::{LoaderComponentId, installed_version_id_for};
    // The identity codec, not the generic 96-byte field bound, limits length.
    let long = "x".repeat(100);
    for (component, loader) in [
        (LoaderComponentId::Fabric, "0.19.5"),
        (LoaderComponentId::Quilt, "0.19.5"),
        (LoaderComponentId::Forge, "0.19.5"),
        (LoaderComponentId::NeoForge, "0.19.5"),
        (LoaderComponentId::Fabric, long.as_str()),
    ] {
        let version = installed_version_id_for(component, "1.20.1", loader).unwrap();
        let mut report = session_report();
        report.version_id = version.clone();
        report.scenario.version_id = Some(version.clone());
        report.logs.push(LogEntry {
            sequence: 1,
            source: super::super::logs::LogStream::Stdout,
            text: version.clone(),
            truncated: false,
        });
        let encoded = encode_report(&report).unwrap();
        let decoded = decode_report(&encoded).unwrap();
        assert_eq!(decoded.version_id, version);
        assert_eq!(decoded.scenario.version_id, report.scenario.version_id);
        assert_eq!(decoded.logs[0].text, super::super::logs::REDACTED_LINE);
        assert_eq!(encode_report(&decoded).unwrap(), encoded);
        let metadata = Arc::new(MetadataStore::in_memory().unwrap());
        let store = LaunchReportStore::new(metadata).unwrap();
        let redactor = Redactor::new(vec![]);
        store.record(decoded, &redactor).unwrap();
        let saved = store.get(&report.session_id).unwrap().unwrap();
        assert_eq!(saved.version_id, version);
        assert_eq!(saved.scenario.version_id.as_deref(), Some(version.as_str()));
    }
}

#[test]
fn typed_versions_reject_malformed_and_sensitive_values() {
    use axial_minecraft::loaders::{LoaderComponentId, installed_version_id_for};
    let canonical =
        installed_version_id_for(LoaderComponentId::Fabric, "1.20.1", "0.19.5").unwrap();
    let cases = [
        ("1.14 Pre-Release 1 ".to_owned(), vec![]),
        (" 1.14 Pre-Release 1".to_owned(), vec![]),
        ("1.14\tPre-Release 1".to_owned(), vec![]),
        ("3D Shareware v1.34".to_owned(), vec!["3D Shareware".into()]),
        ("loader-v2-bad".to_owned(), vec![]),
        (format!("{canonical}="), vec![]),
        ("abc123".repeat(12), vec![]),
        (canonical.clone(), vec![canonical.clone()]),
        (canonical.clone(), vec![canonical[10..25].to_owned()]),
        (canonical.clone(), vec!["1.20.1".to_owned()]),
        (canonical.clone(), vec!["19.5".to_owned()]),
        (
            installed_version_id_for(LoaderComponentId::Fabric, "1.20.1", "raw-secret-token")
                .unwrap(),
            vec![],
        ),
        (
            installed_version_id_for(LoaderComponentId::Fabric, "1.20.1", "/private/credential")
                .unwrap(),
            vec![],
        ),
    ];
    for (version, secrets) in cases {
        let redactor = Redactor::new(secrets);
        let mut report = session_report();
        report.version_id = version.clone();
        report.scenario.version_id = Some(version.clone());
        sanitize_report(&mut report, &redactor).unwrap();
        assert_eq!(report.version_id, "unknown");
        assert!(report.scenario.version_id.is_none());
    }
}

#[test]
fn a_report_survives_reopen_and_its_session_cannot_get_another_one() {
    let temporary_parent = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let root = tempfile::tempdir_in(temporary_parent).unwrap();
    let path = root.path().join("metadata.sqlite");
    let store = LaunchReportStore::new(Arc::new(MetadataStore::open(&path).unwrap())).unwrap();
    let redactor = Redactor::new(vec![]);
    let first = session_report();
    store.record(first.clone(), &redactor).unwrap();
    let mut second = first.clone();
    second.session_id = uuid::Uuid::new_v4().to_string();
    second.recorded_at = "2026-01-01T00:00:03.000Z".into();
    store.record(second.clone(), &redactor).unwrap();
    drop(store);

    let store = LaunchReportStore::new(Arc::new(MetadataStore::open(&path).unwrap())).unwrap();
    store.record(second.clone(), &redactor).unwrap();
    let mut other = second.clone();
    other.exit_code = Some(1);
    assert!(matches!(
        store.record(other, &redactor),
        Err(ReportError::ConflictingSession)
    ));
    assert_eq!(
        store.get(&second.session_id).unwrap().as_ref(),
        Some(&second)
    );
    assert_eq!(store.list_recent(25).unwrap(), [second, first]);
}

#[test]
fn session_report_retry_rejects_misindexed_or_noncanonical_storage() {
    for corruption in ["instance", "recorded_at", "payload"] {
        let metadata = Arc::new(MetadataStore::in_memory().unwrap());
        let store = LaunchReportStore::new(metadata.clone()).unwrap();
        let redactor = Redactor::new(vec![]);
        let report = session_report();
        store.record(report.clone(), &redactor).unwrap();
        metadata
            .transaction(|tx| -> Result<(), ReportError> {
                match corruption {
                    "instance" => {
                        tx.execute("UPDATE launch_reports SET instance_id='different'", [])?;
                    }
                    "recorded_at" => {
                        tx.execute(
                            "UPDATE launch_reports SET recorded_at='2026-01-02T00:00:02.000Z'",
                            [],
                        )?;
                    }
                    "payload" => {
                        let mut saved = stored_report(tx, &report.session_id)?.unwrap();
                        saved.session_outcome.summary = "Invented summary".into();
                        tx.execute(
                            "UPDATE launch_reports SET payload=?1",
                            [serde_json::to_vec(&saved).unwrap()],
                        )?;
                    }
                    _ => unreachable!(),
                }
                Ok(())
            })
            .unwrap();
        assert!(matches!(
            store.get(&report.session_id),
            Err(ReportError::Invalid)
        ));
        assert!(matches!(
            store.record(report, &redactor),
            Err(ReportError::Invalid)
        ));
    }
}

#[test]
fn unreadable_older_reports_do_not_refuse_a_new_one() {
    let metadata = Arc::new(MetadataStore::in_memory().unwrap());
    let store = LaunchReportStore::new(metadata.clone()).unwrap();
    let redactor = Redactor::new(vec![]);
    store.record(session_report(), &redactor).unwrap();
    metadata
        .transaction(|tx| -> Result<(), ReportError> {
            tx.execute("UPDATE launch_reports SET payload=?1", [b"{}"])?;
            Ok(())
        })
        .unwrap();
    let report = session_report();
    store.record(report.clone(), &redactor).unwrap();
    assert!(store.get(&report.session_id).unwrap().is_some());
}

#[test]
fn spawn_timings_keep_invalid_clicks_out_of_the_monotonic_measurement() {
    for click in [None, Some(i64::MAX), Some(-1), Some(1)] {
        let mut stages = Vec::new();
        LaunchClock::received(click).record_spawn(&mut stages);
        assert_eq!(stages.len(), 1);
        assert_eq!(stages[0].stage, "request_to_spawn");
    }
    let mut stages = Vec::new();
    LaunchClock::received(Some(epoch_ms() as i64 - 17)).record_spawn(&mut stages);
    assert_eq!(stages[1].stage, "play_to_spawn");
    assert!(stages[1].duration_ms.unwrap() >= stages[0].duration_ms.unwrap() + 17);
    assert_eq!(stages[0].ended_at_ms, stages[1].ended_at_ms);
}

use cortexmem::db::{Database, NewObservation};
use cortexmem::memory::redact::Redactor;
use cortexmem::memory::transfer::{
    EXPORT_FORMAT_VERSION, ExportData, ExportError, ExportOptions, ImportError, ImportOptions,
    ImportReport,
};
use cortexmem::memory::{MemoryManager, ScrubOptions};
use sha2::{Digest, Sha256};

const FAKE_AWS_KEY: &str = concat!("AKIA", "FAKEFAKEFAKE2345");
const FAKE_GITLAB_TOKEN: &str = concat!("glpat-", "FAKEfakeFAKEfake1234");
const VECTOR_DIM: usize = 384;

fn manager() -> MemoryManager {
    MemoryManager::new(Database::open_in_memory().unwrap(), None)
}

fn raw_observation(project: &str, title: &str, content: &str) -> NewObservation {
    NewObservation {
        project: project.into(),
        title: title.into(),
        content: content.into(),
        obs_type: "discovery".into(),
        concepts: None,
        facts: None,
        files: None,
        topic_key: None,
        scope: "project".into(),
        session_id: None,
    }
}

fn insert_raw(mgr: &MemoryManager, project: &str, title: &str, content: &str) -> i64 {
    let id = mgr
        .db()
        .insert_observation(&raw_observation(project, title, content))
        .unwrap();
    mgr.db().sync_observation_to_fts(id).unwrap();
    id
}

fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn export_all(mgr: &MemoryManager) -> ExportData {
    mgr.export_data(&ExportOptions::default()).unwrap()
}

fn import(mgr: &MemoryManager, data: &ExportData) -> ImportReport {
    mgr.import_data(data, &ImportOptions::default()).unwrap()
}

#[test]
fn should_keep_soft_deleted_observations_in_export_by_default() {
    let mgr = manager();
    insert_raw(&mgr, "proj", "kept", "visible content");
    let deleted = insert_raw(&mgr, "proj", "deleted", "wrong content");
    mgr.db().soft_delete(deleted).unwrap();

    let data = export_all(&mgr);

    assert_eq!(data.observations.len(), 2);
    assert!(!data.is_partial());
}

#[test]
fn should_leave_out_soft_deleted_rows_and_mark_partial_when_excluding_deleted() {
    let mgr = manager();
    let kept = insert_raw(&mgr, "proj", "kept", "visible content");
    let deleted = insert_raw(&mgr, "proj", "deleted", "wrong content");
    mgr.db().soft_delete(deleted).unwrap();

    let data = mgr
        .export_data(&ExportOptions {
            exclude_deleted: true,
            ..ExportOptions::default()
        })
        .unwrap();

    let ids: Vec<i64> = data.observations.iter().map(|o| o.id).collect();
    assert_eq!(ids, vec![kept]);
    assert!(data.is_partial());
    assert!(data.filters.unwrap().exclude_deleted);
}

#[test]
fn should_refuse_replace_with_export_that_excluded_deleted_rows() {
    let source = manager();
    insert_raw(&source, "proj", "kept", "visible content");
    let data = source
        .export_data(&ExportOptions {
            exclude_deleted: true,
            ..ExportOptions::default()
        })
        .unwrap();
    let target = manager();

    let err = target
        .import_data(
            &data,
            &ImportOptions {
                replace: true,
                ..ImportOptions::default()
            },
        )
        .unwrap_err();

    assert!(matches!(
        err.downcast_ref::<ImportError>(),
        Some(ImportError::PartialReplace)
    ));
}

#[test]
fn should_write_format_and_schema_version_in_export_header() {
    let mgr = manager();

    let data = export_all(&mgr);

    assert_eq!(data.format_version, Some(EXPORT_FORMAT_VERSION));
    assert_eq!(
        data.schema_version,
        Some(mgr.db().schema_version().unwrap())
    );
}

#[test]
fn should_refuse_export_and_list_ids_when_observation_holds_secret() {
    let mgr = manager();
    insert_raw(&mgr, "proj", "clean", "nothing to see");
    let leaky = insert_raw(&mgr, "proj", "aws", &format!("key {FAKE_AWS_KEY}"));

    let err = mgr.export_data(&ExportOptions::default()).unwrap_err();

    let Some(ExportError::SecretsFound {
        observation_ids,
        session_ids,
        ..
    }) = err.downcast_ref::<ExportError>()
    else {
        panic!("unexpected error: {err}");
    };
    assert_eq!(observation_ids, &vec![leaky]);
    assert!(session_ids.is_empty());
    assert!(err.to_string().contains(&leaky.to_string()));
}

#[test]
fn should_refuse_export_when_type_or_scope_holds_secret() {
    let mgr = manager();
    let mut in_type = raw_observation("proj", "typed", "clean");
    in_type.obs_type = format!("note {FAKE_AWS_KEY}");
    let mut in_scope = raw_observation("proj", "scoped", "also clean");
    in_scope.scope = format!("GITLAB_TOKEN={FAKE_GITLAB_TOKEN}");
    let typed = mgr.db().insert_observation(&in_type).unwrap();
    let scoped = mgr.db().insert_observation(&in_scope).unwrap();

    let err = mgr.export_data(&ExportOptions::default()).unwrap_err();

    let Some(ExportError::SecretsFound {
        observation_ids, ..
    }) = err.downcast_ref::<ExportError>()
    else {
        panic!("unexpected error: {err}");
    };
    assert_eq!(observation_ids, &vec![typed, scoped]);
}

#[test]
fn should_refuse_export_when_session_directory_holds_secret() {
    let mgr = manager();
    let session = mgr
        .db()
        .create_session("proj", &format!("/tmp/{FAKE_AWS_KEY}"))
        .unwrap();

    let err = mgr.export_data(&ExportOptions::default()).unwrap_err();

    let Some(ExportError::SecretsFound { session_ids, .. }) = err.downcast_ref::<ExportError>()
    else {
        panic!("unexpected error: {err}");
    };
    assert_eq!(session_ids, &vec![session]);
}

#[test]
fn should_refuse_export_when_session_summary_holds_secret() {
    let mgr = manager();
    let session = mgr.db().create_session("proj", "/tmp/proj").unwrap();
    mgr.db()
        .set_session_summary(session, &format!("GITLAB_TOKEN={FAKE_GITLAB_TOKEN}"))
        .unwrap();

    let err = mgr.export_data(&ExportOptions::default()).unwrap_err();

    let Some(ExportError::SecretsFound { session_ids, .. }) = err.downcast_ref::<ExportError>()
    else {
        panic!("unexpected error: {err}");
    };
    assert_eq!(session_ids, &vec![session]);
}

#[test]
fn should_scan_for_secrets_even_when_redaction_is_disabled() {
    let mgr = manager().with_redactor(Redactor::disabled());
    insert_raw(&mgr, "proj", "aws", &format!("key {FAKE_AWS_KEY}"));

    let result = mgr.export_data(&ExportOptions::default());

    assert!(result.is_err());
}

#[test]
fn should_export_secret_rows_when_allow_secrets_is_set() {
    let mgr = manager();
    insert_raw(&mgr, "proj", "aws", &format!("key {FAKE_AWS_KEY}"));

    let data = mgr
        .export_data(&ExportOptions {
            allow_secrets: true,
            ..ExportOptions::default()
        })
        .unwrap();

    assert_eq!(data.observations.len(), 1);
    assert!(data.observations[0].content.contains(FAKE_AWS_KEY));
}

#[test]
fn should_round_trip_sessions_and_link_observations_to_them() {
    let source = manager();
    let session = source.db().create_session("proj", "/work/proj").unwrap();
    source
        .db()
        .set_session_summary(session, "wired the importer")
        .unwrap();
    let mut obs = raw_observation("proj", "linked", "belongs to a session");
    obs.session_id = Some(session);
    source.db().insert_observation(&obs).unwrap();
    let data = export_all(&source);
    let target = manager();
    target.db().create_session("other", "/elsewhere").unwrap();

    let report = import(&target, &data);

    assert_eq!(report.sessions_imported, 1);
    let sessions = target
        .db()
        .list_all_sessions_for_export(Some("proj"))
        .unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].directory, "/work/proj");
    assert_eq!(sessions[0].summary.as_deref(), Some("wired the importer"));
    assert_eq!(sessions[0].started_at, data.sessions[0].started_at);
    let imported = target
        .db()
        .list_all_observations_for_export(Some("proj"), false)
        .unwrap();
    assert_eq!(imported[0].session_id, Some(sessions[0].id));
}

#[test]
fn should_dedupe_sessions_and_observations_when_importing_twice() {
    let source = manager();
    source.db().create_session("proj", "/work/proj").unwrap();
    insert_raw(&source, "proj", "only once", "unique content");
    let data = export_all(&source);
    let target = manager();
    import(&target, &data);

    let second = import(&target, &data);

    assert_eq!(second.sessions_imported, 0);
    assert_eq!(second.sessions_skipped, 1);
    assert_eq!(second.observations_imported, 0);
    assert_eq!(second.observations_skipped, 1);
    assert_eq!(
        target
            .db()
            .list_all_sessions_for_export(None)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn should_reject_import_with_schema_version_newer_than_current() {
    let source = manager();
    insert_raw(&source, "proj", "a", "content a");
    let mut data = export_all(&source);
    data.schema_version = Some(source.db().schema_version().unwrap() + 1);
    let target = manager();

    let err = target
        .import_data(&data, &ImportOptions::default())
        .unwrap_err();

    assert!(matches!(
        err.downcast_ref::<ImportError>(),
        Some(ImportError::SchemaTooNew { .. })
    ));
    assert_eq!(target.db().count_active(None).unwrap(), 0);
}

#[test]
fn should_reject_import_with_format_version_newer_than_supported() {
    let source = manager();
    let mut data = export_all(&source);
    data.format_version = Some(EXPORT_FORMAT_VERSION + 1);
    let target = manager();

    let err = target
        .import_data(&data, &ImportOptions::default())
        .unwrap_err();

    assert!(matches!(
        err.downcast_ref::<ImportError>(),
        Some(ImportError::FormatTooNew { .. })
    ));
}

#[test]
fn should_reject_tampered_content_hash_and_write_nothing() {
    let source = manager();
    insert_raw(&source, "proj", "good", "good content");
    let tampered = insert_raw(&source, "proj", "bad", "original content");
    let mut data = export_all(&source);
    data.observations[1].content = "tampered content".into();
    let target = manager();

    let err = target
        .import_data(&data, &ImportOptions::default())
        .unwrap_err();

    let Some(ImportError::InvalidRows(rejections)) = err.downcast_ref::<ImportError>() else {
        panic!("unexpected error: {err}");
    };
    assert_eq!(rejections.len(), 1);
    assert_eq!(rejections[0].id, tampered);
    assert!(rejections[0].reason.contains("content_hash"));
    assert_eq!(target.db().count_active(None).unwrap(), 0);
}

#[test]
fn should_reject_unknown_tier() {
    let source = manager();
    insert_raw(&source, "proj", "a", "content a");
    let mut data = export_all(&source);
    data.observations[0].tier = "legendary".into();
    let target = manager();

    let err = target
        .import_data(&data, &ImportOptions::default())
        .unwrap_err();

    let Some(ImportError::InvalidRows(rejections)) = err.downcast_ref::<ImportError>() else {
        panic!("unexpected error: {err}");
    };
    assert!(rejections[0].reason.contains("tier"));
}

#[test]
fn should_redact_secrets_in_incoming_rows() {
    let source = manager();
    insert_raw(
        &source,
        "proj",
        "aws",
        &format!("deploy key {FAKE_AWS_KEY}"),
    );
    let session = source.db().create_session("proj", "/work").unwrap();
    source
        .db()
        .set_session_summary(session, &format!("GITLAB_TOKEN={FAKE_GITLAB_TOKEN}"))
        .unwrap();
    let data = source
        .export_data(&ExportOptions {
            allow_secrets: true,
            ..ExportOptions::default()
        })
        .unwrap();
    let target = manager();

    let report = import(&target, &data);

    assert_eq!(report.redacted, 2);
    let stored = target
        .db()
        .list_all_observations_for_export(None, false)
        .unwrap();
    assert!(!stored[0].content.contains(FAKE_AWS_KEY));
    assert_eq!(stored[0].content_hash, sha256_hex(&stored[0].content));
    assert!(
        target
            .db()
            .search_fts(FAKE_AWS_KEY, None, 10)
            .unwrap()
            .is_empty()
    );
    let sessions = target.db().list_all_sessions_for_export(None).unwrap();
    assert!(
        !sessions[0]
            .summary
            .as_deref()
            .unwrap_or_default()
            .contains(FAKE_GITLAB_TOKEN)
    );
}

#[test]
fn should_report_counts_and_write_nothing_on_dry_run() {
    let source = manager();
    source.db().create_session("proj", "/work").unwrap();
    insert_raw(&source, "proj", "a", "content a");
    insert_raw(&source, "proj", "b", "content b");
    let data = export_all(&source);
    let target = manager();

    let report = target
        .import_data(
            &data,
            &ImportOptions {
                dry_run: true,
                ..ImportOptions::default()
            },
        )
        .unwrap();

    assert!(report.dry_run);
    assert_eq!(report.observations_imported, 2);
    assert_eq!(report.sessions_imported, 1);
    assert_eq!(target.db().count_active(None).unwrap(), 0);
    assert!(
        target
            .db()
            .list_all_sessions_for_export(None)
            .unwrap()
            .is_empty()
    );
    assert_eq!(target.db().count_fts_entries().unwrap(), 0);
}

#[test]
fn should_report_rejections_on_dry_run_without_failing() {
    let source = manager();
    insert_raw(&source, "proj", "a", "content a");
    let mut data = export_all(&source);
    data.observations[0].content_hash = "0".repeat(64);
    let target = manager();

    let report = target
        .import_data(
            &data,
            &ImportOptions {
                dry_run: true,
                ..ImportOptions::default()
            },
        )
        .unwrap();

    assert_eq!(report.rejected.len(), 1);
    assert_eq!(target.db().count_active(None).unwrap(), 0);
}

#[test]
fn should_keep_existing_data_when_replace_runs_as_dry_run() {
    let target = manager();
    insert_raw(&target, "proj", "existing", "existing content");
    let data = export_all(&manager());

    target
        .import_data(
            &data,
            &ImportOptions {
                replace: true,
                dry_run: true,
                force: false,
            },
        )
        .unwrap();

    assert_eq!(target.db().count_active(None).unwrap(), 1);
}

#[test]
fn should_clear_vectors_and_search_feedback_on_replace() {
    let target = manager();
    let session = target.db().create_session("proj", "/work").unwrap();
    let existing = insert_raw(&target, "proj", "existing", "existing content");
    target
        .db()
        .insert_vector(existing, &vec![0.1f32; VECTOR_DIM])
        .unwrap();
    target
        .db()
        .record_search_feedback("existing", existing, Some(session))
        .unwrap();
    target
        .db()
        .insert_prompt(Some(session), "keep this prompt", Some("proj"))
        .unwrap();
    let source = manager();
    insert_raw(&source, "proj", "incoming", "incoming content");
    let data = export_all(&source);

    let report = target
        .import_data(
            &data,
            &ImportOptions {
                replace: true,
                dry_run: false,
                force: false,
            },
        )
        .unwrap();

    assert!(report.replaced);
    assert_eq!(target.db().count_vector_entries().unwrap(), 0);
    assert_eq!(target.db().count_search_feedback().unwrap(), 0);
    assert_eq!(target.db().count_fts_entries().unwrap(), 1);
    let stored = target
        .db()
        .list_all_observations_for_export(None, true)
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].title, "incoming");
}

#[test]
fn should_import_v1_4_0_export_without_new_header_fields() {
    let content = "legacy content";
    let json = format!(
        r#"{{
  "version": "1.4.0",
  "exported_at": "2026-11-01 10:00:00",
  "project_filter": null,
  "sessions": [
    {{"id": 7, "project": "legacy", "directory": "/old", "summary": null,
      "started_at": "2026-10-01 09:00:00", "ended_at": null}}
  ],
  "observations": [
    {{"id": 3, "session_id": 7, "project": "legacy", "topic_key": null,
      "type": "decision", "title": "legacy title", "content": "{content}",
      "concepts": null, "facts": null, "files": null, "scope": "project",
      "tier": "buffer", "access_count": 0, "revision_count": 1,
      "content_hash": "{hash}", "created_at": "2026-10-01 09:00:00",
      "updated_at": "2026-10-01 09:00:00", "deleted_at": null}}
  ]
}}"#,
        hash = sha256_hex(content)
    );
    let data: ExportData = serde_json::from_str(&json).unwrap();
    let target = manager();

    let report = import(&target, &data);

    assert_eq!(report.observations_imported, 1);
    assert_eq!(report.sessions_imported, 1);
    assert_eq!(target.db().search_fts("legacy", None, 10).unwrap().len(), 1);
}

#[test]
fn should_not_index_soft_deleted_rows_in_fts_on_import() {
    let source = manager();
    let deleted = insert_raw(&source, "proj", "gone", "obsolete zebra content");
    source.db().soft_delete(deleted).unwrap();
    let data = export_all(&source);
    let target = manager();

    let report = import(&target, &data);

    assert_eq!(report.observations_imported, 1);
    assert!(
        target
            .db()
            .search_fts("zebra", None, 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(report.embed_pending, 0);
}

#[test]
fn should_queue_imported_rows_for_reindex_when_model_unavailable() {
    let source = manager();
    insert_raw(&source, "proj", "a", "content a");
    insert_raw(&source, "proj", "b", "content b");
    let data = export_all(&source);
    let target = manager();

    let report = import(&target, &data);

    assert_eq!(report.embedded, 0);
    assert_eq!(report.embed_pending, 2);
    assert_eq!(
        target
            .db()
            .list_observation_ids_missing_vectors()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        target.db().get_meta("reindex_required").as_deref(),
        Some("true")
    );
}

#[test]
fn should_list_only_active_observations_without_vectors() {
    let mgr = manager();
    let embedded = insert_raw(&mgr, "proj", "a", "content a");
    let missing = insert_raw(&mgr, "proj", "b", "content b");
    let deleted = insert_raw(&mgr, "proj", "c", "content c");
    mgr.db().soft_delete(deleted).unwrap();
    mgr.db()
        .insert_vector(embedded, &vec![0.1f32; VECTOR_DIM])
        .unwrap();

    let ids = mgr.db().list_observation_ids_missing_vectors().unwrap();

    assert_eq!(ids, vec![missing]);
}

#[test]
fn should_report_every_missing_row_as_failed_when_no_model_is_configured() {
    let mgr = manager();
    insert_raw(&mgr, "proj", "a", "content a");

    let (embedded, failed) = mgr.embed_missing().unwrap();

    assert_eq!((embedded, failed), (0, 1));
}

// Requires network to download the model on first run:
// cargo test --test transfer_test -- --ignored
#[test]
#[ignore]
fn should_find_imported_rows_by_vector_search_when_model_is_available() {
    let cache = tempfile::tempdir().unwrap();
    let source = manager();
    insert_raw(&source, "proj", "rust ownership", "borrow checker rules");
    let data = export_all(&source);
    let target = MemoryManager::new(
        Database::open_in_memory().unwrap(),
        Some(cortexmem::embed::EmbeddingManager::new(cache.path())),
    );

    let report = import(&target, &data);

    assert_eq!(report.embedded, 1);
    assert_eq!(target.db().count_vector_entries().unwrap(), 1);
    assert!(
        target
            .db()
            .list_observation_ids_missing_vectors()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn should_export_after_scrub_when_only_files_held_a_secret() {
    let mgr = manager();
    let id = mgr
        .db()
        .insert_observation(&NewObservation {
            files: Some(vec![format!("config/{FAKE_AWS_KEY}.json")]),
            ..raw_observation("proj", "files leak", "clean content")
        })
        .unwrap();
    mgr.db().sync_observation_to_fts(id).unwrap();
    assert!(mgr.export_data(&ExportOptions::default()).is_err());

    let report = mgr.scrub(&ScrubOptions::default()).unwrap();
    let data = mgr.export_data(&ExportOptions::default()).unwrap();

    assert_eq!(report.observation_ids, vec![id]);
    let files = data.observations[0].files.clone().unwrap_or_default();
    assert_eq!(files.len(), 1);
    assert!(!files[0].contains(FAKE_AWS_KEY));
}

#[test]
fn should_block_export_on_topic_key_secret_until_scrub_repairs_it() {
    let mgr = manager();
    let id = mgr
        .db()
        .insert_observation(&NewObservation {
            topic_key: Some(format!("keys/{FAKE_AWS_KEY}")),
            ..raw_observation("proj", "topic", "clean content")
        })
        .unwrap();
    mgr.db().sync_observation_to_fts(id).unwrap();
    let blocked = mgr.export_data(&ExportOptions::default()).unwrap_err();

    let report = mgr.scrub(&ScrubOptions::default()).unwrap();
    let data = mgr.export_data(&ExportOptions::default()).unwrap();

    let Some(ExportError::SecretsFound {
        observation_ids, ..
    }) = blocked.downcast_ref::<ExportError>()
    else {
        panic!("unexpected error: {blocked}");
    };
    assert_eq!(observation_ids, &vec![id]);
    assert_eq!(report.observation_ids, vec![id]);
    let topic_key = data.observations[0].topic_key.clone().unwrap_or_default();
    assert!(topic_key.starts_with("keys/"));
    assert!(!topic_key.contains(FAKE_AWS_KEY));
}

#[test]
fn should_redact_topic_key_secret_on_save() {
    let mgr = manager();

    let result = mgr
        .save_observation(&NewObservation {
            topic_key: Some(format!("keys/{FAKE_AWS_KEY}")),
            ..raw_observation("proj", "topic", "clean content")
        })
        .unwrap();

    let stored = mgr.db().get_observation(result.id).unwrap().unwrap();
    assert_eq!(result.redacted, 1);
    assert!(!stored.topic_key.unwrap_or_default().contains(FAKE_AWS_KEY));
}

#[test]
fn should_redact_topic_key_secret_in_incoming_rows() {
    let source = manager();
    source
        .db()
        .insert_observation(&NewObservation {
            topic_key: Some(format!("keys/{FAKE_AWS_KEY}")),
            ..raw_observation("proj", "topic", "clean content")
        })
        .unwrap();
    let data = source
        .export_data(&ExportOptions {
            allow_secrets: true,
            ..ExportOptions::default()
        })
        .unwrap();
    let target = manager();

    let report = import(&target, &data);

    assert_eq!(report.redacted, 1);
    let stored = target
        .db()
        .list_all_observations_for_export(None, false)
        .unwrap();
    assert!(
        !stored[0]
            .topic_key
            .clone()
            .unwrap_or_default()
            .contains(FAKE_AWS_KEY)
    );
}

fn partial_export(source: &MemoryManager) -> ExportData {
    source
        .export_data(&ExportOptions {
            types: vec!["discovery".into()],
            ..ExportOptions::default()
        })
        .unwrap()
}

#[test]
fn should_refuse_replace_with_partial_export_and_keep_existing_data() {
    let target = manager();
    insert_raw(&target, "proj", "existing", "existing content");
    let source = manager();
    insert_raw(&source, "proj", "incoming", "incoming content");
    let data = partial_export(&source);

    let err = target
        .import_data(
            &data,
            &ImportOptions {
                replace: true,
                ..ImportOptions::default()
            },
        )
        .unwrap_err();

    assert!(matches!(
        err.downcast_ref::<ImportError>(),
        Some(ImportError::PartialReplace)
    ));
    assert_eq!(target.db().count_active(None).unwrap(), 1);
}

#[test]
fn should_refuse_replace_with_legacy_project_filtered_export() {
    let target = manager();
    insert_raw(&target, "proj", "existing", "existing content");
    let mut data = export_all(&manager());
    data.project_filter = Some("proj".into());

    let result = target.import_data(
        &data,
        &ImportOptions {
            replace: true,
            ..ImportOptions::default()
        },
    );

    assert!(result.is_err());
    assert_eq!(target.db().count_active(None).unwrap(), 1);
}

#[test]
fn should_replace_with_partial_export_when_forced() {
    let target = manager();
    insert_raw(&target, "proj", "existing", "existing content");
    let source = manager();
    insert_raw(&source, "proj", "incoming", "incoming content");
    let data = partial_export(&source);

    let report = target
        .import_data(
            &data,
            &ImportOptions {
                replace: true,
                force: true,
                ..ImportOptions::default()
            },
        )
        .unwrap();

    assert!(report.replaced);
    let stored = target
        .db()
        .list_all_observations_for_export(None, true)
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].title, "incoming");
}

#[test]
fn should_merge_partial_export_without_force_when_not_replacing() {
    let target = manager();
    insert_raw(&target, "proj", "existing", "existing content");
    let source = manager();
    insert_raw(&source, "proj", "incoming", "incoming content");
    let data = partial_export(&source);

    target
        .import_data(&data, &ImportOptions::default())
        .unwrap();

    assert_eq!(target.db().count_active(None).unwrap(), 2);
}

fn insert_topic(mgr: &MemoryManager, content: &str) {
    let id = mgr
        .db()
        .insert_observation(&NewObservation {
            topic_key: Some("decisions/auth".into()),
            ..raw_observation("proj", "auth", content)
        })
        .unwrap();
    mgr.db().sync_observation_to_fts(id).unwrap();
}

#[test]
fn should_skip_older_topic_revision_on_plain_import() {
    let source = manager();
    insert_topic(&source, "old decision");
    let mut data = export_all(&source);
    data.observations[0].updated_at = "2000-01-01 00:00:00".into();
    let target = manager();
    insert_topic(&target, "current decision");

    let report = import(&target, &data);

    assert_eq!(report.observations_imported, 0);
    let stored = target
        .db()
        .list_all_observations_for_export(None, false)
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].content, "current decision");
}

#[test]
fn should_apply_newer_topic_revision_on_plain_import() {
    let source = manager();
    insert_topic(&source, "new decision");
    let mut data = export_all(&source);
    data.observations[0].updated_at = "2999-01-01 00:00:00".into();
    let target = manager();
    insert_topic(&target, "current decision");

    import(&target, &data);

    let stored = target
        .db()
        .list_all_observations_for_export(None, false)
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].content, "new decision");
}

#[test]
fn should_allow_export_after_scrub_clears_secret_in_type_and_scope() {
    let mgr = manager();
    mgr.db()
        .insert_observation(&NewObservation {
            obs_type: FAKE_GITLAB_TOKEN.into(),
            scope: format!("token={FAKE_AWS_KEY}"),
            ..raw_observation("proj", "typed", "clean content")
        })
        .unwrap();
    assert!(mgr.export_data(&ExportOptions::default()).is_err());

    let report = mgr.scrub(&ScrubOptions::default()).unwrap();

    assert_eq!(report.observation_ids.len(), 1);
    let data = export_all(&mgr);
    assert!(!data.observations[0].obs_type.contains(FAKE_GITLAB_TOKEN));
    assert!(!data.observations[0].scope.contains(FAKE_AWS_KEY));
}

#[test]
fn should_allow_export_after_scrub_clears_secret_in_session_directory() {
    let mgr = manager();
    insert_raw(&mgr, "proj", "clean", "clean content");
    let session = mgr
        .db()
        .create_session("proj", &format!("/work/{FAKE_AWS_KEY}"))
        .unwrap();
    assert!(mgr.export_data(&ExportOptions::default()).is_err());

    let report = mgr.scrub(&ScrubOptions::default()).unwrap();

    assert_eq!(report.sessions, 1);
    let stored = mgr.db().get_session(session).unwrap().unwrap();
    assert!(!stored.directory.contains(FAKE_AWS_KEY));
    assert!(mgr.export_data(&ExportOptions::default()).is_ok());
}

#[test]
fn should_redact_session_directory_in_incoming_rows() {
    let source = manager();
    insert_raw(&source, "proj", "clean", "clean content");
    source
        .db()
        .create_session("proj", &format!("/work/{FAKE_GITLAB_TOKEN}"))
        .unwrap();
    let data = source
        .export_data(&ExportOptions {
            allow_secrets: true,
            ..ExportOptions::default()
        })
        .unwrap();
    let target = manager();

    let report = import(&target, &data);

    assert_eq!(report.redacted, 1);
    let exported = export_all(&target);
    assert!(!exported.sessions[0].directory.contains(FAKE_GITLAB_TOKEN));
}

#[test]
fn should_forget_git_sync_chunks_and_checkpoints_when_replacing() {
    let target = manager();
    let db = target.db();
    db.record_sync_chunk("chunk-seen").unwrap();
    db.record_published_revisions(&["fingerprint-seen".to_string()])
        .unwrap();
    db.record_sync_checkpoint(
        "git:proj",
        &cortexmem::db::SyncCheckpoint {
            cursor: 7,
            as_of: "2026-12-16 10:00:00".into(),
        },
    )
    .unwrap();
    db.mark_revisions_indexed("proj").unwrap();
    let source = manager();
    insert_raw(&source, "proj", "incoming", "incoming content");
    let data = export_all(&source);

    target
        .import_data(
            &data,
            &ImportOptions {
                replace: true,
                dry_run: false,
                force: false,
            },
        )
        .unwrap();

    let db = target.db();
    assert!(!db.has_sync_chunk("chunk-seen").unwrap());
    assert!(!db.has_published_revision("fingerprint-seen").unwrap());
    assert!(db.get_sync_state("git:proj").unwrap().is_none());
    assert!(!db.revisions_indexed("proj"));
}

#[test]
fn should_not_resurrect_a_locally_deleted_row_that_was_only_read_on_the_exporting_machine() {
    let source = manager();
    let target = manager();
    let id = insert_raw(&source, "proj", "note", "deleted on the target");
    import(&target, &export_all(&source));
    let local = target
        .db()
        .list_all_observations_for_export(Some("proj"), false)
        .unwrap();
    target.db().soft_delete(local[0].id).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    source.db().increment_access_count(id).unwrap();

    import(&target, &export_all(&source));

    let live = target
        .db()
        .list_all_observations_for_export(Some("proj"), false)
        .unwrap();
    assert!(live.is_empty(), "resurrected: {}", live.len());
}

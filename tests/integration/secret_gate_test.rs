use cortexmem::db::{Database, NewObservation};
use cortexmem::memory::MemoryManager;
use cortexmem::memory::allowlist::{AllowanceStatus, Allowlist};
use cortexmem::memory::detect::Detector;
use cortexmem::memory::gate::{Allowance, RowRef, scan_mutations};
use cortexmem::memory::redact::Redactor;
use cortexmem::memory::transfer::{ExportError, ExportOptions, ImportOptions};
use cortexmem::sync::git::{GitSyncError, GitSyncTarget, init_sync_repo, sync_via_git};

const DOC_EXAMPLE: &str = "example config: DB_PASSWORD=Example123 (placeholder from the docs)";
const FAKE_AWS_KEY: &str = concat!("AKIA", "FAKEFAKEFAKE2345");

fn manager() -> MemoryManager {
    MemoryManager::new(Database::open_in_memory().unwrap(), None)
}

fn insert_raw(mgr: &MemoryManager, title: &str, content: &str) -> i64 {
    mgr.db()
        .insert_observation(&NewObservation {
            project: "proj".into(),
            title: title.into(),
            content: content.into(),
            obs_type: "config".into(),
            concepts: None,
            facts: None,
            files: None,
            topic_key: None,
            scope: "project".into(),
            session_id: None,
        })
        .unwrap()
}

fn export_error(mgr: &MemoryManager, options: &ExportOptions) -> ExportError {
    let err = mgr.export_data(options).unwrap_err();
    match err.downcast::<ExportError>() {
        Ok(e) => e,
        Err(other) => panic!("unexpected error: {other}"),
    }
}

#[test]
fn should_list_id_field_and_masked_snippet_with_scrub_and_allow_steps() {
    let mgr = manager();
    let id = insert_raw(&mgr, "deploy", DOC_EXAMPLE);

    let message = export_error(&mgr, &ExportOptions::default()).to_string();

    assert!(message.starts_with("refusing to export: possible secrets found"));
    assert!(message.contains(&format!(
        "observation {id} content [secret_assignment]: …ple config: DB_PASSWORD=[REDACTED:secret_assignment] (placeholder"
    )));
    assert!(!message.contains("Example123"));
    assert!(message.contains(&format!("cortexmem scrub --ids {id} --dry-run")));
    assert!(message.contains(&format!("cortexmem secrets allow {id} --reason")));
    assert!(message.contains(&format!("--allow-ids {id}")));
}

#[test]
fn should_export_a_heuristic_row_allowed_for_this_run_only() {
    let mgr = manager();
    let id = insert_raw(&mgr, "deploy", DOC_EXAMPLE);
    let options = ExportOptions {
        allow_ids: vec![RowRef::Observation(id)],
        ..ExportOptions::default()
    };

    let data = mgr.export_data(&options).unwrap();

    assert_eq!(data.observations.len(), 1);
    assert!(mgr.export_data(&ExportOptions::default()).is_err());
}

#[test]
fn should_never_let_a_known_token_format_through_an_allowance() {
    let mgr = manager();
    let id = insert_raw(&mgr, "aws", &format!("key {FAKE_AWS_KEY}"));
    let row = RowRef::Observation(id);

    let outcome = mgr.allow_secret_rows(&[row], Some("test")).unwrap();
    let err = export_error(
        &mgr,
        &ExportOptions {
            allow_ids: vec![row],
            ..ExportOptions::default()
        },
    );

    assert_eq!(outcome.still_blocked, vec![row]);
    let ExportError::SecretsFound { report, .. } = &err else {
        panic!("unexpected error: {err}");
    };
    assert!(report.findings.iter().all(|f| f.hard));
    let message = err.to_string();
    assert!(message.contains(&format!("known token formats in {id} cannot be allowed")));
    assert!(!message.contains("secrets allow"));
}

#[test]
fn should_export_a_persistently_allowed_row_until_it_is_edited() {
    let mgr = manager();
    let id = insert_raw(&mgr, "deploy", DOC_EXAMPLE);
    mgr.allow_secret_rows(&[RowRef::Observation(id)], Some("docs placeholder"))
        .unwrap();

    let before_edit = mgr.export_data(&ExportOptions::default());
    mgr.db()
        .update_observation_fields(
            id,
            None,
            Some("now DB_PASSWORD=RealPassw0rd99"),
            None,
            None,
            None,
        )
        .unwrap();
    let after_edit = mgr.export_data(&ExportOptions::default());

    assert!(before_edit.is_ok());
    assert!(after_edit.is_err());
    let entries = mgr.list_secret_allowances().unwrap();
    assert_eq!(entries[0].status, AllowanceStatus::Stale);
    assert_eq!(entries[0].reason.as_deref(), Some("docs placeholder"));
}

#[test]
fn should_invalidate_an_allowance_when_only_the_title_changes() {
    let mgr = manager();
    let id = insert_raw(&mgr, "deploy", DOC_EXAMPLE);
    mgr.allow_secret_rows(&[RowRef::Observation(id)], None)
        .unwrap();

    mgr.db()
        .update_observation_fields(id, Some("token=AnotherFake99"), None, None, None, None)
        .unwrap();

    assert!(mgr.export_data(&ExportOptions::default()).is_err());
}

#[test]
fn should_scan_a_row_again_after_its_allowance_is_revoked() {
    let mgr = manager();
    let id = insert_raw(&mgr, "deploy", DOC_EXAMPLE);
    let row = RowRef::Observation(id);
    mgr.allow_secret_rows(&[row], None).unwrap();

    let revoked = mgr
        .revoke_secret_rows(&[row, RowRef::Observation(999)])
        .unwrap();

    assert_eq!(revoked, vec![row]);
    assert!(mgr.export_data(&ExportOptions::default()).is_err());
    assert!(mgr.list_secret_allowances().unwrap().is_empty());
}

#[test]
fn should_allow_a_flagged_session_summary_by_session_ref() {
    let mgr = manager();
    let session = mgr.db().create_session("proj", "/work").unwrap();
    mgr.db()
        .set_session_summary(session, "tested with password=letmein locally")
        .unwrap();
    let blocked = export_error(&mgr, &ExportOptions::default()).to_string();

    mgr.allow_secret_rows(&[RowRef::Session(session)], None)
        .unwrap();

    assert!(blocked.contains(&format!("session {session} summary [secret_assignment]")));
    assert!(blocked.contains(&format!("secrets allow session:{session}")));
    assert!(mgr.export_data(&ExportOptions::default()).is_ok());
}

#[test]
fn should_report_rows_that_do_not_exist_when_allowing() {
    let mgr = manager();

    let outcome = mgr
        .allow_secret_rows(&[RowRef::Observation(42), RowRef::Session(7)], None)
        .unwrap();

    assert!(outcome.allowed.is_empty());
    assert_eq!(
        outcome.missing,
        vec![RowRef::Observation(42), RowRef::Session(7)]
    );
}

#[test]
fn should_let_an_allowed_observation_mutation_through_the_cloud_gate() {
    let mgr = manager();
    let id = insert_raw(&mgr, "deploy", DOC_EXAMPLE);
    let obs = mgr.db().get_observation(id).unwrap().unwrap();
    let payload = serde_json::to_string(&obs).unwrap();
    mgr.db()
        .insert_sync_mutation("observation", &id.to_string(), "insert", &payload, "proj")
        .unwrap();
    let mutations = mgr.db().list_unacked_mutations(10).unwrap();
    let detector = Detector::default();
    let blocked = scan_mutations(
        &detector,
        &mutations,
        &Allowlist::load(mgr.db(), &[]).unwrap(),
    );

    mgr.allow_secret_rows(&[RowRef::Observation(id)], None)
        .unwrap();
    let allowed = scan_mutations(
        &detector,
        &mutations,
        &Allowlist::load(mgr.db(), &[]).unwrap(),
    );

    assert_eq!(blocked.observation_ids(), vec![id]);
    assert!(allowed.is_clean());
}

fn capture_mutation(mgr: &MemoryManager, id: i64, op: &str) {
    let obs = mgr.db().get_observation(id).unwrap().unwrap();
    let payload = serde_json::to_string(&obs).unwrap();
    mgr.db()
        .insert_sync_mutation("observation", &id.to_string(), op, &payload, "proj")
        .unwrap();
}

#[test]
fn should_let_older_unacked_revisions_of_an_allowed_row_through_the_cloud_gate() {
    let mgr = manager();
    let id = insert_raw(&mgr, "deploy", DOC_EXAMPLE);
    capture_mutation(&mgr, id, "insert");
    mgr.db()
        .update_observation_fields(id, Some("deploy notes"), None, None, None, None)
        .unwrap();
    capture_mutation(&mgr, id, "update");
    let mutations = mgr.db().list_unacked_mutations(10).unwrap();

    mgr.allow_secret_rows(&[RowRef::Observation(id)], None)
        .unwrap();
    let report = scan_mutations(
        &Detector::default(),
        &mutations,
        &Allowlist::load(mgr.db(), &[]).unwrap(),
    );

    assert!(report.is_clean(), "{report:?}");
}

#[test]
fn should_keep_flagging_an_older_revision_whose_secret_is_gone_from_the_allowed_row() {
    let mgr = manager();
    let id = insert_raw(&mgr, "deploy", "DB_PASSWORD=RealLeak123 by mistake");
    capture_mutation(&mgr, id, "insert");
    mgr.db()
        .update_observation_fields(id, None, Some(DOC_EXAMPLE), None, None, None)
        .unwrap();
    capture_mutation(&mgr, id, "update");
    let mutations = mgr.db().list_unacked_mutations(10).unwrap();

    mgr.allow_secret_rows(&[RowRef::Observation(id)], None)
        .unwrap();
    let report = scan_mutations(
        &Detector::default(),
        &mutations,
        &Allowlist::load(mgr.db(), &[]).unwrap(),
    );

    assert_eq!(report.mutation_seqs(), vec![mutations[0].seq]);
}

#[test]
fn should_publish_a_persistently_allowed_row_through_git_sync() {
    let db = Database::open_in_memory().unwrap();
    let mgr = MemoryManager::new(db, None);
    let id = insert_raw(&mgr, "deploy", DOC_EXAMPLE);
    let sync_dir = tempfile::tempdir().unwrap();
    init_sync_repo(sync_dir.path(), None).unwrap();
    for args in [
        ["config", "user.email", "dev@example.com"],
        ["config", "user.name", "Dev Example"],
        ["config", "commit.gpgsign", "false"],
    ] {
        std::process::Command::new("git")
            .args(args)
            .current_dir(sync_dir.path())
            .output()
            .unwrap();
    }
    let target = GitSyncTarget {
        sync_dir: sync_dir.path(),
        project: "proj",
    };
    let blocked = sync_via_git(mgr.db(), &target, &Redactor::default()).unwrap_err();

    mgr.allow_secret_rows(&[RowRef::Observation(id)], None)
        .unwrap();
    let (exported, _) = sync_via_git(mgr.db(), &target, &Redactor::default()).unwrap();

    assert!(matches!(
        blocked.downcast_ref::<GitSyncError>(),
        Some(GitSyncError::SecretsFound { .. })
    ));
    assert!(blocked.to_string().contains("refusing to git-sync"));
    assert_eq!(exported, 1);
}

const GENERIC_SECRET_NOTE: &str = "LLC_DB_PASS=FakePassw0rd9 for staging";
const GENERIC_SECRET_VALUE: &str = "fakepassw0rd9";

fn save_untagged(mgr: &MemoryManager, title: &str, content: &str) -> i64 {
    mgr.save_observation(&NewObservation {
        project: "proj".into(),
        title: title.into(),
        content: content.into(),
        obs_type: "config".into(),
        concepts: None,
        facts: None,
        files: None,
        topic_key: None,
        scope: "project".into(),
        session_id: None,
    })
    .unwrap()
    .id
}

#[test]
fn should_never_copy_a_detected_secret_into_auto_tagged_concepts() {
    let mgr = manager();

    let id = save_untagged(&mgr, "db note", GENERIC_SECRET_NOTE);

    let obs = mgr.db().get_observation(id).unwrap().unwrap();
    let concepts = obs.concepts.unwrap_or_default();
    assert!(concepts.iter().any(|c| c == "staging"), "{concepts:?}");
    assert!(
        concepts.iter().all(|c| !c.contains(GENERIC_SECRET_VALUE)),
        "{concepts:?}"
    );
}

#[test]
fn should_export_without_the_secret_after_scrubbing_the_refused_ids() {
    let mgr = manager();
    let id = insert_raw(&mgr, "db note", GENERIC_SECRET_NOTE);
    let leaked_concepts = vec![
        "llc_db_pass".to_string(),
        "staging".to_string(),
        GENERIC_SECRET_VALUE.to_string(),
    ];
    mgr.db()
        .update_observation_fields(id, None, None, Some(&leaked_concepts), None, None)
        .unwrap();
    assert!(mgr.export_data(&ExportOptions::default()).is_err());

    mgr.scrub_rows(false, &[RowRef::Observation(id)]).unwrap();

    let data = mgr.export_data(&ExportOptions::default()).unwrap();
    let json = serde_json::to_string(&data).unwrap().to_lowercase();
    assert!(!json.contains(GENERIC_SECRET_VALUE), "{json}");
    assert!(json.contains("staging"));
}

fn allowed_session_with_flagged_directory(mgr: &MemoryManager) -> i64 {
    let session = mgr
        .db()
        .create_session("proj", "/home/u/proj-DB_PASSWORD=Example123x")
        .unwrap();
    mgr.allow_secret_rows(&[RowRef::Session(session)], None)
        .unwrap();
    session
}

#[test]
fn should_stop_allowing_a_session_whose_directory_changed() {
    let mgr = manager();
    let id = allowed_session_with_flagged_directory(&mgr);
    let mut session = mgr.db().get_session(id).unwrap().unwrap();
    let allowlist = Allowlist::load(mgr.db(), &[]).unwrap();
    let allowed_before = allowlist.allows_session(&session);

    session.directory = "/home/u/other DB_PASSWORD=RealProd2024pw".into();

    assert!(allowed_before);
    assert!(!allowlist.allows_session(&session));
}

#[test]
fn should_refuse_export_of_a_replace_imported_session_that_reuses_an_allowed_id() {
    let mgr = manager();
    let id = allowed_session_with_flagged_directory(&mgr);
    let mut data = mgr.export_data(&ExportOptions::default()).unwrap();
    let imported = data.sessions.iter_mut().find(|s| s.id == id).unwrap();
    imported.directory = "/home/u/other DB_PASSWORD=RealProd2024pw".into();

    mgr.import_data(
        &data,
        &ImportOptions {
            replace: true,
            dry_run: false,
            force: false,
        },
    )
    .unwrap();

    assert!(mgr.list_secret_allowances().unwrap().is_empty());
    let message = export_error(&mgr, &ExportOptions::default()).to_string();
    assert!(message.contains(&format!("session {id} directory")));
}

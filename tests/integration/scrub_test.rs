use cortexmem::db::{Database, NewObservation};
use cortexmem::mcp::CortexMemServer;
use cortexmem::memory::gate::RowRef;
use cortexmem::memory::{ScrubOptions, ScrubReport};
use sha2::{Digest, Sha256};

const LEAKED_CONTENT: &str = concat!(
    "token glpat-",
    "FAKEfakeFAKEfake1234 for key AKIA",
    "FAKEFAKEFAKE2345"
);
const SECRET_WORD: &str = "FAKEfakeFAKEfake1234";

fn raw_observation(project: &str, title: &str, content: &str) -> NewObservation {
    NewObservation {
        project: project.into(),
        title: title.into(),
        content: content.into(),
        obs_type: "config".into(),
        concepts: Some(vec!["database".into()]),
        facts: Some(vec![format!("fact {content}")]),
        files: None,
        topic_key: None,
        scope: "project".into(),
        session_id: None,
    }
}

fn insert_raw(db: &Database, project: &str, title: &str, content: &str) -> i64 {
    let id = db
        .insert_observation(&raw_observation(project, title, content))
        .unwrap();
    db.sync_observation_to_fts(id).unwrap();
    id
}

fn sha256_hex(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn scrub(server: &CortexMemServer, dry_run: bool, project: Option<&str>) -> ScrubReport {
    server
        .call_scrub(&ScrubOptions {
            dry_run,
            project: project.map(String::from),
            ..ScrubOptions::default()
        })
        .unwrap()
}

#[test]
fn should_report_without_writing_when_dry_run() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "proj", "Leak", LEAKED_CONTENT);
    let server = CortexMemServer::new(db, None);

    let report = scrub(&server, true, None);

    assert_eq!(report.observation_ids, vec![id]);
    assert!(report.redactions >= 2);
    let obs = server.call_get(id).unwrap().unwrap();
    assert_eq!(obs.content, LEAKED_CONTENT);
    let mgr = server.memory_lock();
    assert_eq!(mgr.db().search_fts(SECRET_WORD, None, 10).unwrap().len(), 1);
    assert_eq!(mgr.db().get_meta("reindex_required"), None);
}

#[test]
fn should_list_masked_findings_when_dry_run() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "proj", "Leak", LEAKED_CONTENT);
    let server = CortexMemServer::new(db, None);

    let report = scrub(&server, true, None);

    assert_eq!(report.findings.len(), report.redactions);
    let content_finding = report
        .findings
        .iter()
        .find(|f| f.kind.label() == "aws_access_key")
        .unwrap();
    assert_eq!(content_finding.source, "observation");
    assert_eq!(content_finding.id, id);
    assert!(
        content_finding
            .context
            .contains("for key [REDACTED:aws_access_key]")
    );
    assert!(
        report
            .findings
            .iter()
            .all(|f| !f.context.contains(SECRET_WORD))
    );
}

#[test]
fn should_redact_existing_observation_and_recompute_hash() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "proj", "Leak", LEAKED_CONTENT);
    let server = CortexMemServer::new(db, None);

    let report = scrub(&server, false, None);

    let obs = server.call_get(id).unwrap().unwrap();
    assert_eq!(report.observation_ids, vec![id]);
    assert!(!obs.content.contains(SECRET_WORD));
    assert!(obs.content.contains("[REDACTED:gitlab_token]"));
    assert!(obs.content.contains("[REDACTED:aws_access_key]"));
    assert_eq!(obs.content_hash, sha256_hex(&obs.content));
    let facts = obs.facts.unwrap_or_default().join(" ");
    assert!(!facts.contains(SECRET_WORD));
}

#[test]
fn should_remove_secret_from_fts_and_index_redacted_text() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "proj", "Leak", LEAKED_CONTENT);
    let server = CortexMemServer::new(db, None);

    scrub(&server, false, None);

    let mgr = server.memory_lock();
    assert!(
        mgr.db()
            .search_fts(SECRET_WORD, None, 10)
            .unwrap()
            .is_empty()
    );
    let hits = mgr.db().search_fts("REDACTED", None, 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].rowid, id);
}

#[test]
fn should_drop_stale_vector_and_mark_reindex_when_no_embedding_model() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "proj", "Leak", LEAKED_CONTENT);
    db.insert_vector(id, &vec![0.1_f32; 384]).unwrap();
    let server = CortexMemServer::new(db, None);

    let report = scrub(&server, false, None);

    assert!(report.reindex_required);
    assert_eq!(report.reembedded, 0);
    let mgr = server.memory_lock();
    assert_eq!(mgr.db().count_vector_entries().unwrap(), 0);
    assert_eq!(
        mgr.db().get_meta("reindex_required"),
        Some("true".to_string())
    );
}

#[test]
fn should_scrub_soft_deleted_rows_without_reindexing_them_in_fts() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "proj", "Leak", LEAKED_CONTENT);
    let server = CortexMemServer::new(db, None);
    server.call_delete(id).unwrap();

    let report = scrub(&server, false, None);

    assert_eq!(report.observation_ids, vec![id]);
    let obs = server.call_get(id).unwrap().unwrap();
    assert!(!obs.content.contains(SECRET_WORD));
    let mgr = server.memory_lock();
    assert!(
        mgr.db()
            .search_fts("REDACTED", None, 10)
            .unwrap()
            .is_empty()
    );
    assert!(mgr.db().search_fts("Leak", None, 10).unwrap().is_empty());
}

#[test]
fn should_only_scrub_requested_project() {
    let db = Database::open_in_memory().unwrap();
    let in_scope = insert_raw(&db, "alpha", "Leak", LEAKED_CONTENT);
    let out_of_scope = insert_raw(&db, "beta", "Leak", LEAKED_CONTENT);
    let server = CortexMemServer::new(db, None);

    let report = scrub(&server, false, Some("alpha"));

    assert_eq!(report.observation_ids, vec![in_scope]);
    let untouched = server.call_get(out_of_scope).unwrap().unwrap();
    assert_eq!(untouched.content, LEAKED_CONTENT);
}

#[test]
fn should_leave_clean_rows_untouched() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "proj", "Clean", "Use JWT with refresh tokens");
    let server = CortexMemServer::new(db, None);
    let before = server.call_get(id).unwrap().unwrap();

    let report = scrub(&server, false, None);

    assert!(report.observation_ids.is_empty());
    assert_eq!(report.redactions, 0);
    assert!(!report.reindex_required);
    let after = server.call_get(id).unwrap().unwrap();
    assert_eq!(after.content_hash, before.content_hash);
    assert_eq!(after.updated_at, before.updated_at);
}

#[test]
fn should_scrub_prompts_feedback_sessions_and_sync_payloads() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "proj", "Clean", "nothing secret");
    let session = db.create_session("proj", "/tmp").unwrap();
    db.set_session_summary(session, concat!("rotated AKIA", "FAKEFAKEFAKE2345"))
        .unwrap();
    db.insert_prompt(
        Some(session),
        concat!("use glpat-", "FAKEfakeFAKEfakeTok3n please"),
        Some("proj"),
    )
    .unwrap();
    db.record_search_feedback(concat!("AKIA", "FAKEFAKEFAKE2345"), id, Some(session))
        .unwrap();
    let payload = serde_json::json!({"content": concat!("key AKIA", "FAKEFAKEFAKE2345"), "id": id})
        .to_string();
    db.insert_sync_mutation("observation", &id.to_string(), "insert", &payload, "proj")
        .unwrap();
    let server = CortexMemServer::new(db, None);

    let report = scrub(&server, false, None);

    assert_eq!(report.prompts, 1);
    assert_eq!(report.feedback, 1);
    assert_eq!(report.sessions, 1);
    assert_eq!(report.mutations, 1);
    let prompts = server.call_recent_prompts(Some("proj"), 10).unwrap();
    assert_eq!(prompts[0].content, "use [REDACTED:gitlab_token] please");
    let session_row = server.call_get_session(session).unwrap().unwrap();
    assert_eq!(
        session_row.summary.as_deref(),
        Some("rotated [REDACTED:aws_access_key]")
    );
    let mgr = server.memory_lock();
    assert!(
        mgr.db()
            .search_prompts("FAKEfakeFAKEfakeTok3n", None, 10)
            .unwrap()
            .is_empty()
    );
    let feedback = mgr.db().list_feedback_for_scrub(None).unwrap();
    assert_eq!(feedback[0].text, "[REDACTED:aws_access_key]");
    let mutations = mgr.db().list_unacked_mutations(10).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&mutations[0].payload).unwrap();
    assert_eq!(parsed["content"], "key [REDACTED:aws_access_key]");
    assert_eq!(parsed["id"], id);
}

#[test]
fn should_keep_scrubbed_observation_mutation_importable_on_other_devices() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "proj", "Leak", LEAKED_CONTENT);
    let payload = serde_json::to_string(&db.get_observation(id).unwrap().unwrap()).unwrap();
    db.insert_sync_mutation("observation", &id.to_string(), "insert", &payload, "proj")
        .unwrap();
    let server = CortexMemServer::new(db, None);
    scrub(&server, false, None);
    let scrubbed = server
        .memory_lock()
        .db()
        .list_unacked_mutations(10)
        .unwrap();
    let obs: cortexmem::db::Observation = serde_json::from_str(&scrubbed[0].payload).unwrap();
    let other = Database::open_in_memory().unwrap();

    let imported = cortexmem::memory::transfer::import_synced(
        &other,
        &cortexmem::memory::redact::Redactor::default(),
        &[],
        std::slice::from_ref(&obs),
    )
    .unwrap();

    assert!(imported.rejected.is_empty(), "{:?}", imported.rejected);
    assert_eq!(imported.observations_imported, 1);
    assert_eq!(obs.content_hash, sha256_hex(&obs.content));
}

#[test]
fn should_bump_revision_and_timestamp_of_scrubbed_observation() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "proj", "Leak", LEAKED_CONTENT);
    db.backdate_observation(id, 2).unwrap();
    let before = db.get_observation(id).unwrap().unwrap();
    let server = CortexMemServer::new(db, None);

    scrub(&server, false, None);

    let after = server.call_get(id).unwrap().unwrap();
    assert_eq!(after.revision_count, before.revision_count + 1);
    assert!(after.updated_at > before.updated_at);
}

#[test]
fn should_retire_older_row_when_scrub_collapses_two_topic_keys() {
    let db = Database::open_in_memory().unwrap();
    let mut first = raw_observation("proj", "first", "first body");
    first.topic_key = Some(concat!("token glpat-", "FAKEfakeFAKEfake1234One").into());
    let older = db.insert_observation(&first).unwrap();
    db.backdate_observation(older, 2).unwrap();
    let mut second = raw_observation("proj", "second", "second body");
    second.topic_key = Some(concat!("token glpat-", "FAKEfakeFAKEfake1234Two").into());
    let newer = db.insert_observation(&second).unwrap();
    let server = CortexMemServer::new(db, None);

    scrub(&server, false, None);

    assert!(
        server
            .call_get(older)
            .unwrap()
            .unwrap()
            .deleted_at
            .is_some()
    );
    assert!(
        server
            .call_get(newer)
            .unwrap()
            .unwrap()
            .deleted_at
            .is_none()
    );
}

#[test]
fn should_scan_with_default_rules_when_redaction_is_disabled() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "proj", "Leak", LEAKED_CONTENT);
    let server = CortexMemServer::new(db, None)
        .with_redactor(cortexmem::memory::redact::Redactor::disabled());

    let report = scrub(&server, false, None);

    assert_eq!(report.observation_ids, vec![id]);
    let obs = server.call_get(id).unwrap().unwrap();
    assert!(!obs.content.contains(SECRET_WORD));
}

#[test]
fn should_flag_unpushed_mutations_that_hold_secrets() {
    let db = Database::open_in_memory().unwrap();
    let clean = serde_json::json!({"content": "nothing secret"}).to_string();
    let leaky = serde_json::json!({"content": "password=hunter2"}).to_string();
    db.insert_sync_mutation("observation", "1", "insert", &clean, "proj")
        .unwrap();
    let leaky_seq = db
        .insert_sync_mutation("observation", "2", "insert", &leaky, "proj")
        .unwrap();
    let mutations = db.list_unacked_mutations(10).unwrap();

    let report = cortexmem::memory::gate::scan_mutations(
        &cortexmem::memory::detect::Detector::default(),
        &mutations,
        &cortexmem::memory::gate::NoAllowance,
    );

    assert_eq!(report.mutation_seqs(), vec![leaky_seq]);
    assert_eq!(report.observation_ids(), vec![2]);
    assert_eq!(report.findings[0].field, "content");
}

#[test]
fn should_scrub_canonical_project_when_given_an_alias() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "legal_contracts_api", "Leak", LEAKED_CONTENT);
    let map = [(".wt-api-*".to_string(), "legal_contracts_api".to_string())]
        .into_iter()
        .collect();
    let server = CortexMemServer::new(db, None)
        .with_project_aliases(cortexmem::project::ProjectAliases::new(&map));

    let report = scrub(&server, true, Some(".wt-api-279"));

    assert_eq!(report.observation_ids, vec![id]);
}

fn alias_server(db: Database) -> CortexMemServer {
    let map = [("oldname".to_string(), "newname".to_string())]
        .into_iter()
        .collect();
    CortexMemServer::new(db, None)
        .with_project_aliases(cortexmem::project::ProjectAliases::new(&map))
}

#[test]
fn should_scrub_legacy_alias_rows_when_given_the_canonical_project() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "oldname", "Leak", LEAKED_CONTENT);
    let server = alias_server(db);

    let report = scrub(&server, true, Some("newname"));

    assert_eq!(report.observation_ids, vec![id]);
}

#[test]
fn should_scrub_legacy_alias_rows_when_given_the_alias_itself() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "oldname", "Leak", LEAKED_CONTENT);
    let server = alias_server(db);

    let report = scrub(&server, false, Some("oldname"));

    assert_eq!(report.observation_ids, vec![id]);
    let obs = server.call_get(id).unwrap().unwrap();
    assert!(!obs.content.contains(SECRET_WORD));
}

#[test]
fn should_redact_session_directory_on_session_start() {
    let server = CortexMemServer::new(Database::open_in_memory().unwrap(), None);

    let session = server
        .call_session_start("proj", concat!("/work/glpat-", "FAKEfakeFakePassw0rd1234"))
        .unwrap();

    let stored = server.call_get_session(session).unwrap().unwrap();
    assert!(!stored.directory.contains(SECRET_WORD));
}

fn file_contains(path: &std::path::Path, needle: &str) -> bool {
    std::fs::read(path)
        .map(|bytes| bytes.windows(needle.len()).any(|w| w == needle.as_bytes()))
        .unwrap_or(false)
}

#[test]
fn should_leave_no_secret_bytes_in_db_or_wal_file_after_scrub_using_temp_file_db() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scrub.db");
    let db = Database::open(&path).unwrap();
    for i in 0..20 {
        insert_raw(&db, "proj", &format!("Leak {i}"), LEAKED_CONTENT);
    }
    let server = CortexMemServer::new(db, None);

    let report = scrub(&server, false, None);

    let wal = dir.path().join("scrub.db-wal");
    assert!(report.purged, "purge did not complete");
    assert!(!file_contains(&path, SECRET_WORD), "secret left in db file");
    assert!(!file_contains(&wal, SECRET_WORD), "secret left in WAL");
}

#[test]
fn should_report_incomplete_purge_when_another_connection_blocks_vacuum_using_temp_file_db() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("busy.db");
    let db = Database::open(&path).unwrap();
    insert_raw(&db, "proj", "Leak", LEAKED_CONTENT);
    let server = CortexMemServer::new(db, None);
    let reader = rusqlite::Connection::open(&path).unwrap();
    reader
        .execute_batch("PRAGMA busy_timeout = 0; BEGIN;")
        .unwrap();
    let _: i64 = reader
        .query_row("SELECT count(*) FROM observations", [], |r| r.get(0))
        .unwrap();

    let report = scrub(&server, false, None);

    assert_eq!(report.observation_ids.len(), 1);
    assert!(!report.purged);
}

const HEURISTIC_CONTENT: &str = "deploy with DB_PASSWORD=FakePassw0rd then restart";

fn scrub_ids(server: &CortexMemServer, dry_run: bool, ids: &[RowRef]) -> ScrubReport {
    server
        .call_scrub(&ScrubOptions {
            dry_run,
            ids: ids.to_vec(),
            ..ScrubOptions::default()
        })
        .unwrap()
}

#[test]
fn should_leave_heuristic_matches_alone_when_scrubbing_without_ids() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "proj", "Deploy", HEURISTIC_CONTENT);
    let server = CortexMemServer::new(db, None);

    let report = scrub(&server, false, None);

    assert!(report.observation_ids.is_empty());
    assert_eq!(
        server.call_get(id).unwrap().unwrap().content,
        HEURISTIC_CONTENT
    );
}

#[test]
fn should_redact_heuristic_matches_only_in_the_given_rows() {
    let db = Database::open_in_memory().unwrap();
    let target = insert_raw(&db, "proj", "Deploy", HEURISTIC_CONTENT);
    let other = insert_raw(&db, "proj", "Other", "other DB_PASSWORD=OtherPassw0rd here");
    let payload = serde_json::json!({"content": HEURISTIC_CONTENT}).to_string();
    db.insert_sync_mutation(
        "observation",
        &target.to_string(),
        "insert",
        &payload,
        "proj",
    )
    .unwrap();
    let server = CortexMemServer::new(db, None);

    let report = scrub_ids(&server, false, &[RowRef::Observation(target)]);

    assert_eq!(report.observation_ids, vec![target]);
    assert_eq!(report.mutations, 1);
    let scrubbed = server.call_get(target).unwrap().unwrap();
    assert_eq!(
        scrubbed.content,
        "deploy with DB_PASSWORD=[REDACTED:secret_assignment] then restart"
    );
    assert_eq!(scrubbed.content_hash, sha256_hex(&scrubbed.content));
    assert!(
        server
            .call_get(other)
            .unwrap()
            .unwrap()
            .content
            .contains("OtherPassw0rd")
    );
    let mgr = server.memory_lock();
    let mutations = mgr.db().list_unacked_mutations(10).unwrap();
    assert!(!mutations[0].payload.contains(SECRET_WORD));
}

#[test]
fn should_show_masked_before_and_after_without_writing_on_targeted_dry_run() {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "proj", "Deploy", HEURISTIC_CONTENT);
    let server = CortexMemServer::new(db, None);

    let report = scrub_ids(&server, true, &[RowRef::Observation(id)]);

    let finding = report
        .findings
        .iter()
        .find(|f| f.masked_original.contains("DB_PASSWORD="))
        .unwrap();
    assert!(
        finding
            .context
            .contains("DB_PASSWORD=[REDACTED:secret_assignment] then")
    );
    assert!(
        finding
            .masked_original
            .contains("DB_PASSWORD=F*********** then")
    );
    assert!(
        report
            .findings
            .iter()
            .all(|f| !f.masked_original.contains(SECRET_WORD))
    );
    assert_eq!(
        server.call_get(id).unwrap().unwrap().content,
        HEURISTIC_CONTENT
    );
}

#[test]
fn should_scrub_a_session_given_as_session_ref_and_report_unknown_rows() {
    let db = Database::open_in_memory().unwrap();
    let session = db.create_session("proj", "/work").unwrap();
    db.set_session_summary(session, "rotated password=hunter2xyz")
        .unwrap();
    let server = CortexMemServer::new(db, None);

    let report = scrub_ids(
        &server,
        false,
        &[RowRef::Session(session), RowRef::Observation(424242)],
    );

    assert_eq!(report.sessions, 1);
    assert_eq!(report.missing, vec![RowRef::Observation(424242)]);
    let row = server.call_get_session(session).unwrap().unwrap();
    assert_eq!(
        row.summary.as_deref(),
        Some("rotated password=[REDACTED:secret_assignment]")
    );
}

fn soft_secret_server() -> (CortexMemServer, i64) {
    let db = Database::open_in_memory().unwrap();
    let id = insert_raw(&db, "proj", "pg", "DB_PASSWORD=Xk29fakeVal9");
    (CortexMemServer::new(db, None), id)
}

#[test]
fn should_queue_a_cloud_upsert_when_scrubbing_a_row_the_cloud_already_has() {
    let (server, id) = soft_secret_server();
    {
        let mgr = server.memory_lock();
        let payload =
            serde_json::json!({"content": "DB_PASSWORD=Xk29fakeVal9", "id": id}).to_string();
        let seq = mgr
            .db()
            .insert_sync_mutation("observation", &id.to_string(), "insert", &payload, "proj")
            .unwrap();
        mgr.db().ack_mutations(seq).unwrap();
    }

    scrub_ids(&server, false, &[RowRef::Observation(id)]);

    let mgr = server.memory_lock();
    let pending = mgr.db().list_unacked_mutations(10).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].op, "upsert");
    assert_eq!(pending[0].entity_key, id.to_string());
    assert!(!pending[0].payload.contains("Xk29fakeVal9"));
    assert!(pending[0].payload.contains("[REDACTED:"));
}

#[test]
fn should_not_queue_a_cloud_update_for_a_row_never_sent_to_the_cloud() {
    let (server, id) = soft_secret_server();

    scrub_ids(&server, false, &[RowRef::Observation(id)]);

    let mgr = server.memory_lock();
    assert!(mgr.db().list_unacked_mutations(10).unwrap().is_empty());
}

#[test]
fn should_queue_a_cloud_tombstone_for_a_row_retired_by_a_topic_key_collision() {
    let db = Database::open_in_memory().unwrap();
    let mut ids = Vec::new();
    for key in [
        concat!("creds/glpat-", "FAKEfakeFAKEfake1234"),
        concat!("creds/glpat-", "FAKEfakeFAKEfake5678"),
    ] {
        let mut row = raw_observation("proj", "creds", "rotation notes");
        row.topic_key = Some(key.into());
        let id = db.insert_observation(&row).unwrap();
        let seq = db
            .insert_sync_mutation("observation", &id.to_string(), "insert", "{}", "proj")
            .unwrap();
        db.ack_mutations(seq).unwrap();
        ids.push(id);
    }
    let server = CortexMemServer::new(db, None);

    scrub(&server, false, None);

    let mgr = server.memory_lock();
    let pending = mgr.db().list_unacked_mutations(10).unwrap();
    let keys: Vec<String> = pending.iter().map(|m| m.entity_key.clone()).collect();
    assert_eq!(keys, vec![ids[0].to_string(), ids[1].to_string()]);
    assert!(pending.iter().all(|m| m.op == "upsert"));
    assert!(pending.iter().all(|m| !m.payload.contains(SECRET_WORD)));
    let retired: serde_json::Value = serde_json::from_str(&pending[0].payload).unwrap();
    assert!(retired["deleted_at"].is_string());
    assert_eq!(retired["revision_count"], 2);
}

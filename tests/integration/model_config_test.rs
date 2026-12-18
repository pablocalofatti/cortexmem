use cortexmem::config::Config;
use cortexmem::db::Database;
use cortexmem::embed::EMBEDDING_DIMENSION;
use cortexmem::mcp::CortexMemServer;
use cortexmem::memory::ModelState;

const MODEL_A: &str = "AllMiniLML6V2";
const MODEL_B: &str = "BGESmallENV15";

fn config_with_model(model: &str) -> Config {
    let mut config = Config::default();
    config.embedding.model = model.to_string();
    config
}

fn db_with_vectors_from(model: &str) -> Database {
    let db = Database::open_in_memory().unwrap();
    db.set_meta("embedding_model", model).unwrap();
    db.insert_vector(999, &vec![0.1_f32; EMBEDDING_DIMENSION])
        .unwrap();
    db
}

fn open(db: Database, model: &str) -> CortexMemServer {
    let cache = tempfile::tempdir().unwrap();
    CortexMemServer::open_with_database(db, cache.path(), &config_with_model(model)).unwrap()
}

#[test]
fn should_use_configured_model_when_opening_server() {
    let server = open(Database::open_in_memory().unwrap(), MODEL_B);

    let mgr = server.memory_lock();
    assert_eq!(mgr.embed_mgr().unwrap().model_name(), MODEL_B);
}

#[test]
fn should_record_configured_model_and_dimension_on_fresh_database() {
    let server = open(Database::open_in_memory().unwrap(), MODEL_B);

    assert_eq!(server.embedding_model_state().unwrap(), ModelState::Matched);
    let mgr = server.memory_lock();
    assert_eq!(
        mgr.db().get_meta("embedding_model").as_deref(),
        Some(MODEL_B)
    );
    assert_eq!(
        mgr.db().get_meta("embedding_dimension"),
        Some(EMBEDDING_DIMENSION.to_string())
    );
}

#[test]
fn should_open_file_backed_database_with_configured_model() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("cortexmem.db");

    let server = CortexMemServer::open(&path, &config_with_model(MODEL_B)).unwrap();

    let mgr = server.memory_lock();
    assert_eq!(mgr.embed_mgr().unwrap().model_name(), MODEL_B);
    assert_eq!(
        mgr.db().get_meta("embedding_model").as_deref(),
        Some(MODEL_B)
    );
}

#[test]
fn should_report_mismatch_without_overwriting_stored_model() {
    let db = db_with_vectors_from(MODEL_A);

    let server = open(db, MODEL_B);

    assert_eq!(
        server.embedding_model_state().unwrap(),
        ModelState::Mismatch {
            stored: MODEL_A.to_string(),
            configured: MODEL_B.to_string(),
        }
    );
    let mgr = server.memory_lock();
    assert_eq!(
        mgr.db().get_meta("embedding_model").as_deref(),
        Some(MODEL_A)
    );
}

#[test]
fn should_refuse_vector_writes_on_save_when_model_mismatches() {
    let db = Database::open_in_memory().unwrap();
    db.set_meta("embedding_model", MODEL_A).unwrap();
    db.insert_vector(999, &vec![0.1_f32; EMBEDDING_DIMENSION])
        .unwrap();
    let server = open(db, MODEL_B);

    let result = server
        .call_save(
            "proj",
            "mismatch title",
            "mismatch content about vectors",
            "discovery",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

    assert!(!result.was_embedded);
    let mgr = server.memory_lock();
    assert_eq!(mgr.db().count_vector_entries().unwrap(), 1);
    assert!(mgr.db().get_observation(result.id).unwrap().is_some());
}

#[test]
fn should_fail_embed_missing_clearly_when_model_mismatches() {
    let db = db_with_vectors_from(MODEL_A);
    let server = open(db, MODEL_B);

    let err = server.memory_lock().embed_missing().unwrap_err();

    let message = err.to_string();
    assert!(message.contains(MODEL_A));
    assert!(message.contains(MODEL_B));
    assert!(message.contains("cortexmem reindex"));
}

#[test]
fn should_report_configured_model_in_status_summary() {
    let server = open(Database::open_in_memory().unwrap(), MODEL_B);

    let summary = server.embedding_model_summary();

    assert!(summary.contains(MODEL_B));
    assert!(summary.contains("not downloaded"));
}

#[test]
fn should_report_stored_model_in_status_summary_when_mismatched() {
    let db = db_with_vectors_from(MODEL_A);
    let server = open(db, MODEL_B);

    let summary = server.embedding_model_summary();

    assert!(summary.contains(MODEL_B));
    assert!(summary.contains(MODEL_A));
    assert!(summary.contains("cortexmem reindex"));
}

#[test]
fn should_fall_back_to_text_search_when_model_mismatches() {
    let db = db_with_vectors_from(MODEL_A);
    let server = open(db, MODEL_B);
    server
        .call_save(
            "proj",
            "Ownership rules",
            "borrow checker ownership",
            "discovery",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

    let results = server.call_search("ownership", Some("proj"), None, None, Some(5));

    assert_eq!(results.len(), 1);
}

#[test]
fn should_stop_vector_writes_when_another_process_reindexes_with_different_model() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cortexmem.db");
    let server = CortexMemServer::open(&path, &config_with_model(MODEL_A)).unwrap();
    let other = Database::open(&path).unwrap();
    other.replace_all_vectors(&[], MODEL_B).unwrap();

    let result = server
        .call_save(
            "proj",
            "after reindex title",
            "content saved after another process reindexed",
            "discovery",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

    assert!(!result.was_embedded);
    assert_eq!(
        server.embedding_model_state().unwrap(),
        ModelState::Mismatch {
            stored: MODEL_B.to_string(),
            configured: MODEL_A.to_string(),
        }
    );
    assert!(server.memory_lock().search_embed_mgr().is_none());
    assert_eq!(other.count_vector_entries().unwrap(), 0);
}

#[test]
fn should_adopt_configured_model_when_stored_model_has_no_vectors() {
    let db = Database::open_in_memory().unwrap();
    db.set_meta("embedding_model", MODEL_A).unwrap();

    let server = open(db, MODEL_B);

    assert_eq!(server.embedding_model_state().unwrap(), ModelState::Matched);
    assert_eq!(
        server
            .memory_lock()
            .db()
            .get_meta("embedding_model")
            .as_deref(),
        Some(MODEL_B)
    );
}

#[test]
fn should_hint_full_reindex_when_model_mismatches() {
    let server = open(db_with_vectors_from(MODEL_A), MODEL_B);
    server
        .call_save(
            "proj",
            "pending title",
            "content saved while the model mismatches",
            "discovery",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

    let hint = server.memory_lock().embedding_hint().unwrap().unwrap();

    assert!(hint.contains("`cortexmem reindex`"), "{hint}");
    assert!(!hint.contains("--missing"), "{hint}");
}

#[test]
fn should_flag_reindex_required_when_save_cannot_embed() {
    let server = open(db_with_vectors_from(MODEL_A), MODEL_B);

    server
        .call_save(
            "proj",
            "unembedded title",
            "content that could not be embedded",
            "discovery",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

    assert_eq!(
        server
            .memory_lock()
            .db()
            .get_meta("reindex_required")
            .as_deref(),
        Some("true")
    );
}

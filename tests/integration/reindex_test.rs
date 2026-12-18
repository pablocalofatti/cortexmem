use cortexmem::db::{Database, NewObservation};
use cortexmem::memory::MemoryManager;

fn test_observation(title: &str) -> NewObservation {
    NewObservation {
        project: "test".into(),
        title: title.into(),
        content: format!("Content about {title}"),
        obs_type: "discovery".into(),
        concepts: None,
        facts: None,
        files: None,
        topic_key: None,
        scope: "project".into(),
        session_id: None,
    }
}

#[test]
fn should_list_all_active_observation_ids() {
    let db = Database::open_in_memory().unwrap();
    let mgr = MemoryManager::new(db, None);
    mgr.save_observation(&test_observation("first")).unwrap();
    mgr.save_observation(&test_observation("second")).unwrap();

    let ids = mgr.db().list_all_observation_ids().unwrap();
    assert_eq!(ids.len(), 2);
}

fn vector(value: f32) -> Vec<f32> {
    vec![value; cortexmem::embed::EMBEDDING_DIMENSION]
}

#[test]
fn should_replace_vectors_and_record_model_in_one_swap() {
    let db = Database::open_in_memory().unwrap();
    db.set_meta("embedding_model", "AllMiniLML6V2").unwrap();
    db.insert_vector(1, &vector(0.1)).unwrap();
    db.insert_vector(2, &vector(0.2)).unwrap();

    db.replace_all_vectors(&[(3, vector(0.3))], "BGESmallENV15")
        .unwrap();

    assert_eq!(db.count_vector_entries().unwrap(), 1);
    assert_eq!(
        db.get_meta("embedding_model").as_deref(),
        Some("BGESmallENV15")
    );
}

#[test]
fn should_keep_old_vectors_and_model_when_swap_fails_midway() {
    let db = Database::open_in_memory().unwrap();
    db.set_meta("embedding_model", "AllMiniLML6V2").unwrap();
    db.insert_vector(1, &vector(0.1)).unwrap();
    db.insert_vector(2, &vector(0.2)).unwrap();

    let result = db.replace_all_vectors(&[(1, vector(0.5)), (2, vec![0.5; 3])], "BGESmallENV15");

    assert!(result.is_err());
    assert_eq!(db.count_vector_entries().unwrap(), 2);
    assert_eq!(
        db.get_meta("embedding_model").as_deref(),
        Some("AllMiniLML6V2")
    );
}

#[test]
fn should_leave_vectors_intact_when_model_cannot_be_loaded() {
    let db = Database::open_in_memory().unwrap();
    db.insert_vector(1, &vector(0.1)).unwrap();
    let cache = tempfile::tempdir().unwrap();
    let embed = cortexmem::embed::EmbeddingManager::new_with_model(cache.path(), "NotARealModel");
    let mgr = MemoryManager::new(db, Some(embed));
    mgr.db()
        .set_meta("embedding_model", "NotARealModel")
        .unwrap();

    let result = mgr.reindex_all();

    assert!(result.is_err());
    assert_eq!(mgr.db().count_vector_entries().unwrap(), 1);
}

#[test]
fn should_refuse_full_reindex_without_embedding_manager() {
    let db = Database::open_in_memory().unwrap();
    db.insert_vector(1, &vector(0.1)).unwrap();
    let mgr = MemoryManager::new(db, None);

    let result = mgr.reindex_all();

    assert!(result.is_err());
    assert_eq!(mgr.db().count_vector_entries().unwrap(), 1);
}

// Requires network to download the model on first run:
// cargo test --test reindex_test -- --ignored
#[test]
#[ignore]
fn should_reembed_all_rows_and_clear_mismatch_after_full_reindex() {
    let db = Database::open_in_memory().unwrap();
    db.set_meta("embedding_model", "AllMiniLML6V2").unwrap();
    let cache = tempfile::tempdir().unwrap();
    let mut config = cortexmem::config::Config::default();
    config.embedding.model = "BGESmallENV15".to_string();
    let server =
        cortexmem::mcp::CortexMemServer::open_with_database(db, cache.path(), &config).unwrap();
    server
        .call_save("proj", "t", "c", "discovery", None, None, None, None, None)
        .unwrap();

    let report = server.call_reindex().unwrap();

    assert_eq!((report.embedded, report.failed), (1, 0));
    assert_eq!(
        server.embedding_model_state().unwrap(),
        cortexmem::memory::ModelState::Matched
    );
}

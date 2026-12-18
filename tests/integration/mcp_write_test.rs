use cortexmem::db::Database;
use cortexmem::mcp::CortexMemServer;
use cortexmem::memory::DedupResult;

fn test_server() -> CortexMemServer {
    let db = Database::open_in_memory().unwrap();
    CortexMemServer::new(db, None)
}

#[test]
fn mem_save_should_return_id_and_dedup_status() {
    let server = test_server();
    let result = server.call_save(
        "testproject",
        "Auth decision",
        "Chose JWT over sessions",
        "decision",
        Some(vec!["auth".into()]),
        None,
        None,
        None,
        None,
    );
    assert!(result.is_ok());
    let save_result = result.unwrap();
    assert!(save_result.id > 0);
    assert!(matches!(save_result.dedup_status, DedupResult::NewContent));
}

#[test]
fn mem_save_should_dedup_hash_match() {
    let server = test_server();
    let r1 = server
        .call_save(
            "testproject",
            "Auth decision",
            "Chose JWT over sessions",
            "decision",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

    let r2 = server
        .call_save(
            "testproject",
            "Auth decision",
            "Chose JWT over sessions",
            "decision",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

    assert!(matches!(r2.dedup_status, DedupResult::HashMatch(_)));
    assert_eq!(r2.id, r1.id);
}

#[test]
fn mem_save_should_upsert_topic_key() {
    let server = test_server();
    let r1 = server
        .call_save(
            "testproject",
            "Auth v1",
            "Original auth content",
            "decision",
            None,
            None,
            None,
            Some("architecture/auth".into()),
            None,
        )
        .unwrap();

    let r2 = server
        .call_save(
            "testproject",
            "Auth v2",
            "Updated auth content",
            "decision",
            None,
            None,
            None,
            Some("architecture/auth".into()),
            None,
        )
        .unwrap();

    assert!(matches!(r2.dedup_status, DedupResult::TopicKeyUpsert(_)));
    assert_eq!(r2.id, r1.id);

    // Verify content was updated
    let obs = server.call_get(r1.id).unwrap().unwrap();
    assert_eq!(obs.title, "Auth v2");
    assert_eq!(obs.content, "Updated auth content");
}

#[test]
fn mem_update_should_modify_fields() {
    let server = test_server();
    let result = server
        .call_save(
            "testproject",
            "Original title",
            "Original content",
            "decision",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

    server
        .call_update(result.id, Some("Updated title"), None, None, None, None)
        .unwrap();

    let obs = server.call_get(result.id).unwrap().unwrap();
    assert_eq!(obs.title, "Updated title");
    assert_eq!(obs.content, "Original content"); // unchanged
    assert_eq!(obs.revision_count, 2); // starts at 1 (insert) + 1 (update)
}

#[test]
fn mem_update_should_recompute_hash() {
    let server = test_server();
    let result = server
        .call_save(
            "testproject",
            "Title",
            "Original content",
            "decision",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

    let obs_before = server.call_get(result.id).unwrap().unwrap();

    server
        .call_update(
            result.id,
            None,
            Some("New content entirely"),
            None,
            None,
            None,
        )
        .unwrap();

    let obs_after = server.call_get(result.id).unwrap().unwrap();
    assert_ne!(obs_before.content_hash, obs_after.content_hash);
    assert_eq!(obs_after.content, "New content entirely");
}

#[test]
fn mem_session_summary_should_persist() {
    let server = test_server();

    // Start a session first
    let session_id = server
        .call_session_start("testproject", "/tmp/test")
        .unwrap();

    // Save summary
    server
        .call_session_summary(session_id, "Implemented auth module with JWT")
        .unwrap();

    // Verify it's stored
    let session = server.call_get_session(session_id).unwrap().unwrap();
    assert_eq!(
        session.summary.as_deref(),
        Some("Implemented auth module with JWT")
    );
}

#[test]
fn should_hard_delete_observation_and_remove_from_fts() {
    let server = test_server();
    let result = server
        .call_save(
            "proj",
            "to-delete",
            "content",
            "discovery",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let id = result.id;
    assert!(server.call_get(id).unwrap().is_some());
    server.call_hard_delete(id).unwrap();
    assert!(server.call_get(id).unwrap().is_none());
    let results = server.call_search("to-delete", Some("proj"), None, None, None);
    assert!(results.is_empty());
}

fn aliased_server() -> CortexMemServer {
    let map = [(".wt-api-*".to_string(), "legal_contracts_api".to_string())]
        .into_iter()
        .collect();
    test_server().with_project_aliases(cortexmem::project::ProjectAliases::new(&map))
}

#[test]
fn mem_save_should_store_canonical_project_when_alias_matches() {
    let server = aliased_server();

    let saved = server
        .call_save(
            ".wt-api-279",
            "Nonce",
            "Own nonce manager",
            "decision",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

    let obs = server.call_get(saved.id).unwrap().unwrap();
    assert_eq!(obs.project, "legal_contracts_api");
}

#[test]
fn session_start_should_store_canonical_project_when_alias_matches() {
    let server = aliased_server();

    let session_id = server.call_session_start(".wt-api-279", "/tmp/x").unwrap();

    let session = server.call_get_session(session_id).unwrap().unwrap();
    assert_eq!(session.project, "legal_contracts_api");
}

#[test]
fn context_should_read_canonical_project_when_queried_with_alias_name() {
    let server = aliased_server();
    server
        .call_save(
            "legal_contracts_api",
            "Limiter",
            "RPC read limiter",
            "decision",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

    let context = server.call_context(Some(".wt-api-279"), 10).unwrap();

    assert_eq!(context.len(), 1);
    assert_eq!(context[0].title, "Limiter");
}

#[test]
fn save_prompt_should_store_canonical_project_when_alias_matches() {
    let server = aliased_server();

    server
        .call_save_prompt(None, "fix the nonce", Some(".wt-api-279"))
        .unwrap();

    let prompts = server
        .call_recent_prompts(Some("legal_contracts_api"), 10)
        .unwrap();
    assert_eq!(prompts.len(), 1);
}

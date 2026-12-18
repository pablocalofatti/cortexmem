use cortexmem::db::{Database, NewObservation};
use cortexmem::memory::redact::Redactor;
use cortexmem::sync::git::{GitSyncError, GitSyncTarget, SyncChunk, init_sync_repo, sync_via_git};
use sha2::{Digest, Sha256};

fn local_sync_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    init_sync_repo(dir.path(), None).unwrap();
    git(dir.path(), &["config", "user.email", FAKE_AUTHOR_EMAIL]);
    git(dir.path(), &["config", "user.name", "Dev Example"]);
    git(dir.path(), &["config", "commit.gpgsign", "false"]);
    dir
}

fn publish_via_sync(db: &Database, project: &str) -> Vec<serde_json::Value> {
    let dir = local_sync_repo();
    sync(db, dir.path(), project).unwrap();
    if count_chunk_files(dir.path(), project) == 0 {
        return Vec::new();
    }
    read_chunks(dir.path(), project)
}

fn import_via_sync(db: &Database, json: &str) -> usize {
    let dir = local_sync_repo();
    let chunk: serde_json::Value = serde_json::from_str(json).unwrap();
    let name = chunk["chunk_id"].as_str().unwrap();
    plant_chunk(dir.path(), "proj", name, json);
    sync(db, dir.path(), "proj").unwrap().1
}

#[test]
fn should_publish_chunk_from_observations() {
    let db = Database::open_in_memory().unwrap();
    save(&db, "proj", "Test obs", "Content");

    let chunks = publish_via_sync(&db, "proj");

    assert_eq!(chunks.len(), 1);
    assert!(!chunks[0]["chunk_id"].as_str().unwrap().is_empty());
    assert_eq!(chunks[0]["project"], "proj");
    assert_eq!(chunks[0]["observations"][0]["title"], "Test obs");
    assert_eq!(chunks[0]["observations"][0]["content"], "Content");
}

#[test]
fn should_publish_sessions_referenced_by_chunk_rows() {
    let db = Database::open_in_memory().unwrap();
    let session = db.create_session("proj", "/tmp/dir").unwrap();
    db.insert_observation(&NewObservation {
        session_id: Some(session),
        ..new_observation("proj", "linked", "linked content")
    })
    .unwrap();

    let chunks = publish_via_sync(&db, "proj");

    assert_eq!(chunks[0]["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(chunks[0]["sessions"][0]["project"], "proj");
}

#[test]
fn should_publish_no_chunk_for_unknown_project() {
    let db = Database::open_in_memory().unwrap();

    let chunks = publish_via_sync(&db, "nonexistent");

    assert!(chunks.is_empty());
}

fn new_observation(project: &str, title: &str, content: &str) -> NewObservation {
    NewObservation {
        project: project.to_string(),
        title: title.to_string(),
        content: content.to_string(),
        obs_type: "decision".to_string(),
        concepts: None,
        facts: None,
        files: None,
        topic_key: None,
        scope: "project".to_string(),
        session_id: None,
    }
}

const FAKE_AWS_KEY: &str = concat!("AKIA", "FAKEFAKEFAKE2345");

fn sha256_hex(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn chunk_observation(id: i64, title: &str, content: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "session_id": null,
        "project": "proj",
        "topic_key": null,
        "type": "decision",
        "title": title,
        "content": content,
        "concepts": null,
        "facts": null,
        "files": null,
        "scope": "project",
        "tier": "buffer",
        "access_count": 0,
        "revision_count": 1,
        "content_hash": sha256_hex(content),
        "created_at": "2026-03-09T00:00:00",
        "updated_at": "2026-03-09T00:00:00",
        "deleted_at": null
    })
}

fn chunk_json(
    chunk_id: &str,
    observations: Vec<serde_json::Value>,
    sessions: Vec<serde_json::Value>,
) -> String {
    serde_json::json!({
        "chunk_id": chunk_id,
        "source": "test-host",
        "project": "proj",
        "exported_at": "2026-03-09T00:00:00+00:00",
        "observations": observations,
        "sessions": sessions
    })
    .to_string()
}

#[test]
fn should_import_chunk_with_dedup() {
    let db = Database::open_in_memory().unwrap();
    let json = chunk_json(
        "test-chunk-001",
        vec![chunk_observation(1, "Imported obs", "Imported content")],
        vec![],
    );

    let first = import_via_sync(&db, &json);
    let second = import_via_sync(&db, &json);

    assert_eq!(first, 1);
    assert_eq!(second, 0);
}

#[test]
fn should_dedup_observations_by_content_hash() {
    let db = Database::open_in_memory().unwrap();
    let chunk_a = chunk_json(
        "chunk-aaa",
        vec![chunk_observation(1, "Obs A", "Same content")],
        vec![],
    );
    let chunk_b = chunk_json(
        "chunk-bbb",
        vec![chunk_observation(2, "Obs B", "Same content")],
        vec![],
    );

    let imported_a = import_via_sync(&db, &chunk_a);
    let imported_b = import_via_sync(&db, &chunk_b);

    assert_eq!(imported_a, 1);
    assert_eq!(imported_b, 0);
}

#[test]
fn should_redact_secrets_and_keep_deleted_rows_out_of_fts_when_importing_chunk() {
    let db = Database::open_in_memory().unwrap();
    let mut deleted = chunk_observation(2, "gone", "obsolete zebra content");
    deleted["deleted_at"] = serde_json::json!("2026-03-10T00:00:00");
    let mut leaky = chunk_observation(1, "aws", &format!("deploy key {FAKE_AWS_KEY}"));
    leaky["topic_key"] = serde_json::json!(format!("keys/{FAKE_AWS_KEY}"));
    let json = chunk_json("chunk-legacy", vec![leaky, deleted], vec![]);

    let imported = import_via_sync(&db, &json);

    assert_eq!(imported, 2);
    let stored = db.list_all_observations_for_export(None, true).unwrap();
    let aws = stored.iter().find(|o| o.title == "aws").unwrap();
    assert!(!aws.content.contains(FAKE_AWS_KEY));
    assert!(
        !aws.topic_key
            .clone()
            .unwrap_or_default()
            .contains(FAKE_AWS_KEY)
    );
    assert_eq!(aws.content_hash, sha256_hex(&aws.content));
    assert!(db.search_fts(FAKE_AWS_KEY, None, 10).unwrap().is_empty());
    assert!(db.search_fts("zebra", None, 10).unwrap().is_empty());
}

#[test]
fn should_skip_tampered_rows_and_import_unknown_tier_rows_as_buffer() {
    let db = Database::open_in_memory().unwrap();
    let mut tampered = chunk_observation(1, "tampered", "original content");
    tampered["content_hash"] = serde_json::json!("abc123notarealhash");
    let mut odd_tier = chunk_observation(2, "odd", "odd tier content");
    odd_tier["tier"] = serde_json::json!("legendary");
    let valid = chunk_observation(3, "valid", "valid content");
    let json = chunk_json("chunk-mixed", vec![tampered, odd_tier, valid], vec![]);

    let imported = import_via_sync(&db, &json);

    assert_eq!(imported, 2);
    let mut stored = db.list_all_observations_for_export(None, true).unwrap();
    stored.sort_by(|a, b| a.title.cmp(&b.title));
    let summary: Vec<(&str, &str)> = stored
        .iter()
        .map(|o| (o.title.as_str(), o.tier.as_str()))
        .collect();
    assert_eq!(summary, vec![("odd", "buffer"), ("valid", "buffer")]);
}

#[test]
fn should_import_chunk_sessions_and_link_observations() {
    let db = Database::open_in_memory().unwrap();
    let session = serde_json::json!({
        "id": 42,
        "project": "proj",
        "directory": "/remote/work",
        "summary": concat!("GITLAB_TOKEN=glpat-", "FAKEfakeFAKEfake1234"),
        "started_at": "2026-03-09 10:00:00",
        "ended_at": null
    });
    let mut linked = chunk_observation(1, "linked", "linked content");
    linked["session_id"] = serde_json::json!(42);
    let json = chunk_json("chunk-sessions", vec![linked], vec![session]);

    import_via_sync(&db, &json);

    let sessions = db.list_all_sessions_for_export(None).unwrap();
    assert_eq!(sessions.len(), 1);
    assert!(
        !sessions[0]
            .summary
            .clone()
            .unwrap_or_default()
            .contains(concat!("glpat-", "FAKEfakeFAKEfake1234"))
    );
    let stored = db.list_all_observations_for_export(None, false).unwrap();
    assert_eq!(stored[0].session_id, Some(sessions[0].id));
}

#[test]
fn should_flag_reindex_when_chunk_rows_are_imported_without_embeddings() {
    let db = Database::open_in_memory().unwrap();
    let json = chunk_json(
        "chunk-embed",
        vec![chunk_observation(1, "fresh", "fresh content")],
        vec![],
    );

    import_via_sync(&db, &json);

    assert_eq!(db.get_meta("reindex_required").as_deref(), Some("true"));
}

#[test]
fn should_roundtrip_chunk_export_import() {
    let source_db = Database::open_in_memory().unwrap();
    let target_db = Database::open_in_memory().unwrap();

    let obs = NewObservation {
        project: "proj".to_string(),
        title: "Roundtrip test".to_string(),
        content: "Roundtrip content".to_string(),
        obs_type: "insight".to_string(),
        concepts: Some(vec!["rust".to_string(), "sync".to_string()]),
        facts: None,
        files: Some(vec!["src/main.rs".to_string()]),
        topic_key: Some("roundtrip-key".to_string()),
        scope: "project".to_string(),
        session_id: None,
    };
    source_db.insert_observation(&obs).unwrap();

    let chunks = publish_via_sync(&source_db, "proj");
    let json = serde_json::to_string(&chunks[0]).unwrap();

    let imported = import_via_sync(&target_db, &json);
    assert_eq!(imported, 1);

    let target_obs = target_db
        .list_all_observations_for_export(Some("proj"), false)
        .unwrap();
    assert_eq!(target_obs.len(), 1);
    assert_eq!(target_obs[0].title, "Roundtrip test");
    assert_eq!(target_obs[0].content, "Roundtrip content");
    assert_eq!(
        target_obs[0].concepts,
        Some(vec!["rust".to_string(), "sync".to_string()])
    );
    assert_eq!(target_obs[0].files, Some(vec!["src/main.rs".to_string()]));
    assert_eq!(target_obs[0].topic_key.as_deref(), Some("roundtrip-key"));
}

fn count_chunk_files(sync_dir: &std::path::Path, project: &str) -> usize {
    std::fs::read_dir(sync_dir.join("chunks").join(project))
        .map(|entries| entries.count())
        .unwrap_or(0)
}

#[test]
fn should_refuse_git_sync_without_writing_chunk_when_observation_holds_secret() {
    let db = Database::open_in_memory().unwrap();
    let leaky = db
        .insert_observation(&NewObservation {
            project: "proj".to_string(),
            title: "aws".to_string(),
            content: concat!("key AKIA", "FAKEFAKEFAKE2345").to_string(),
            obs_type: "config".to_string(),
            concepts: None,
            facts: None,
            files: None,
            topic_key: None,
            scope: "project".to_string(),
            session_id: None,
        })
        .unwrap();
    let sync_dir = tempfile::tempdir().unwrap();
    let target = GitSyncTarget {
        sync_dir: sync_dir.path(),
        project: "proj",
    };

    let err = sync_via_git(&db, &target, &Redactor::disabled()).unwrap_err();

    let Some(GitSyncError::SecretsFound {
        observation_ids, ..
    }) = err.downcast_ref::<GitSyncError>()
    else {
        panic!("unexpected error: {err}");
    };
    assert_eq!(observation_ids, &vec![leaky]);
    assert!(!err.to_string().contains("--allow-secrets"));
    assert_eq!(count_chunk_files(sync_dir.path(), "proj"), 0);
}

#[test]
fn should_refuse_git_sync_when_session_summary_holds_secret() {
    let db = Database::open_in_memory().unwrap();
    let session = db.create_session("proj", "/tmp/proj").unwrap();
    db.set_session_summary(
        session,
        concat!("GITLAB_TOKEN=glpat-", "FAKEfakeFAKEfake1234"),
    )
    .unwrap();
    db.insert_observation(&NewObservation {
        project: "proj".to_string(),
        title: "linked".to_string(),
        content: "linked content".to_string(),
        obs_type: "decision".to_string(),
        concepts: None,
        facts: None,
        files: None,
        topic_key: None,
        scope: "project".to_string(),
        session_id: Some(session),
    })
    .unwrap();
    let sync_dir = tempfile::tempdir().unwrap();
    let target = GitSyncTarget {
        sync_dir: sync_dir.path(),
        project: "proj",
    };

    let err = sync_via_git(&db, &target, &Redactor::default()).unwrap_err();

    let Some(GitSyncError::SecretsFound { session_ids, .. }) = err.downcast_ref::<GitSyncError>()
    else {
        panic!("unexpected error: {err}");
    };
    assert_eq!(session_ids, &vec![session]);
    assert_eq!(count_chunk_files(sync_dir.path(), "proj"), 0);
}

const FAKE_AUTHOR_EMAIL: &str = "dev@example.com";

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn clone_sync_repo(remote: &std::path::Path, dir: &std::path::Path) {
    init_sync_repo(dir, remote.to_str()).unwrap();
    git(dir, &["config", "user.email", FAKE_AUTHOR_EMAIL]);
    git(dir, &["config", "user.name", "Dev Example"]);
    git(dir, &["config", "commit.gpgsign", "false"]);
}

struct SyncFixture {
    _root: tempfile::TempDir,
    remote: std::path::PathBuf,
    clone_a: std::path::PathBuf,
    clone_b: std::path::PathBuf,
}

fn sync_fixture() -> SyncFixture {
    let root = tempfile::tempdir().unwrap();
    let remote = root.path().join("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "--bare", "-q"]);
    let clone_a = root.path().join("clone-a");
    let clone_b = root.path().join("clone-b");
    clone_sync_repo(&remote, &clone_a);
    clone_sync_repo(&remote, &clone_b);
    SyncFixture {
        _root: root,
        remote,
        clone_a,
        clone_b,
    }
}

fn save(db: &Database, project: &str, title: &str, content: &str) -> i64 {
    db.insert_observation(&NewObservation {
        project: project.to_string(),
        title: title.to_string(),
        content: content.to_string(),
        obs_type: "decision".to_string(),
        concepts: None,
        facts: None,
        files: None,
        topic_key: None,
        scope: "project".to_string(),
        session_id: None,
    })
    .unwrap()
}

fn sync(db: &Database, dir: &std::path::Path, project: &str) -> anyhow::Result<(usize, usize)> {
    sync_via_git(
        db,
        &GitSyncTarget {
            sync_dir: dir,
            project,
        },
        &Redactor::default(),
    )
}

fn commit_count(dir: &std::path::Path) -> usize {
    git(dir, &["rev-list", "--count", "HEAD"])
        .trim()
        .parse()
        .unwrap()
}

fn read_chunks(dir: &std::path::Path, project: &str) -> Vec<serde_json::Value> {
    std::fs::read_dir(dir.join("chunks").join(project))
        .unwrap()
        .map(|e| {
            serde_json::from_str(&std::fs::read_to_string(e.unwrap().path()).unwrap()).unwrap()
        })
        .collect()
}

#[test]
fn should_reject_path_traversal_project_names_before_touching_sync_dir() {
    let db = Database::open_in_memory().unwrap();
    let root = tempfile::tempdir().unwrap();
    let sync_dir = root.path().join("repo");
    std::fs::create_dir_all(&sync_dir).unwrap();
    save(&db, "../x", "evil", "evil content");

    for name in ["../x", "..", ".", "a/b", "", "a\\b", "proj name"] {
        let err = sync(&db, &sync_dir, name).unwrap_err();

        assert!(
            matches!(
                err.downcast_ref::<GitSyncError>(),
                Some(GitSyncError::InvalidProjectName { .. })
            ),
            "project {name:?} was not rejected: {err}"
        );
    }
    assert!(!sync_dir.join("chunks").exists());
    assert!(!root.path().join("x").exists());
}

#[test]
fn should_stage_only_the_written_chunk_file() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    save(&db, "proj", "first", "first content");
    std::fs::write(fixture.clone_a.join("stray.txt"), "not for git").unwrap();

    sync(&db, &fixture.clone_a, "proj").unwrap();

    let tracked = git(&fixture.clone_a, &["ls-files"]);
    assert!(!tracked.contains("stray.txt"));
    assert_eq!(tracked.lines().count(), 1);
    assert!(tracked.starts_with("chunks/proj/"));
}

#[test]
fn should_record_git_author_email_in_chunk() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    save(&db, "proj", "first", "first content");

    sync(&db, &fixture.clone_a, "proj").unwrap();

    let chunks = read_chunks(&fixture.clone_a, "proj");
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0]["author"], FAKE_AUTHOR_EMAIL);
}

#[test]
fn should_produce_no_chunk_when_nothing_new_since_last_sync() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    save(&db, "proj", "first", "first content");
    sync(&db, &fixture.clone_a, "proj").unwrap();
    let commits_before = commit_count(&fixture.clone_a);

    let (exported, _) = sync(&db, &fixture.clone_a, "proj").unwrap();

    assert_eq!(exported, 0);
    assert_eq!(count_chunk_files(&fixture.clone_a, "proj"), 1);
    assert_eq!(commit_count(&fixture.clone_a), commits_before);
}

#[test]
fn should_export_only_rows_newer_than_cursor_in_next_chunk() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    save(&db, "proj", "first", "first content");
    sync(&db, &fixture.clone_a, "proj").unwrap();
    let second = save(&db, "proj", "second", "second content");

    let (exported, _) = sync(&db, &fixture.clone_a, "proj").unwrap();

    assert_eq!(exported, 1);
    let chunks = read_chunks(&fixture.clone_a, "proj");
    let newest = chunks
        .iter()
        .find(|c| c["observations"][0]["title"] == "second")
        .unwrap();
    assert_eq!(newest["observations"].as_array().unwrap().len(), 1);
    assert_eq!(newest["observations"][0]["id"], second);
}

#[test]
fn should_keep_cursors_independent_per_project() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    save(&db, "alpha", "a1", "alpha content");
    sync(&db, &fixture.clone_a, "alpha").unwrap();
    save(&db, "beta", "b1", "beta content");

    let (exported, _) = sync(&db, &fixture.clone_a, "beta").unwrap();

    assert_eq!(exported, 1);
}

#[test]
fn should_exclude_soft_deleted_rows_from_git_sync_chunk() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    save(&db, "proj", "kept", "kept content");
    let gone = save(&db, "proj", "gone", "gone content");
    db.soft_delete(gone).unwrap();

    let (exported, _) = sync(&db, &fixture.clone_a, "proj").unwrap();

    assert_eq!(exported, 1);
    let chunks = read_chunks(&fixture.clone_a, "proj");
    let titles: Vec<&str> = chunks[0]["observations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, vec!["kept"]);
}

#[test]
fn should_block_commit_when_new_row_holds_secret_after_clean_sync() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    save(&db, "proj", "clean", "clean content");
    sync(&db, &fixture.clone_a, "proj").unwrap();
    let commits_before = commit_count(&fixture.clone_a);
    let leaky = save(&db, "proj", "aws", &format!("key {FAKE_AWS_KEY}"));

    let err = sync(&db, &fixture.clone_a, "proj").unwrap_err();

    let Some(GitSyncError::SecretsFound {
        observation_ids, ..
    }) = err.downcast_ref::<GitSyncError>()
    else {
        panic!("unexpected error: {err}");
    };
    assert_eq!(observation_ids, &vec![leaky]);
    assert_eq!(count_chunk_files(&fixture.clone_a, "proj"), 1);
    assert_eq!(commit_count(&fixture.clone_a), commits_before);
}

#[test]
fn should_share_rows_between_clones_without_echoing_imported_rows_back() {
    let fixture = sync_fixture();
    let db_a = Database::open_in_memory().unwrap();
    let db_b = Database::open_in_memory().unwrap();
    save(&db_a, "proj", "from a", "content from a");
    sync(&db_a, &fixture.clone_a, "proj").unwrap();

    let (_, imported) = sync(&db_b, &fixture.clone_b, "proj").unwrap();
    let (exported_again, _) = sync(&db_b, &fixture.clone_b, "proj").unwrap();

    assert_eq!(imported, 1);
    assert_eq!(exported_again, 0);
    let stored = db_b
        .list_all_observations_for_export(Some("proj"), false)
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].title, "from a");
    assert_eq!(count_chunk_files(&fixture.clone_b, "proj"), 1);
}

#[test]
fn should_not_reimport_own_chunk_after_pull() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    save(&db, "proj", "mine", "my content");

    let (exported, imported) = sync(&db, &fixture.clone_a, "proj").unwrap();

    assert_eq!(exported, 1);
    assert_eq!(imported, 0);
}

#[test]
fn should_read_legacy_chunks_without_author_field() {
    let json = chunk_json(
        "legacy-no-author",
        vec![chunk_observation(1, "legacy", "legacy content")],
        vec![],
    );

    let chunk: SyncChunk = serde_json::from_str(&json).unwrap();

    assert_eq!(chunk.author, None);
}

fn remote_chunk_files(remote: &std::path::Path, project: &str) -> Vec<String> {
    let prefix = format!("chunks/{project}/");
    git(remote, &["ls-tree", "-r", "--name-only", "HEAD"])
        .lines()
        .filter(|line| line.starts_with(&prefix))
        .map(str::to_string)
        .collect()
}

fn live_contents(db: &Database, project: &str) -> Vec<String> {
    let mut contents: Vec<String> = db
        .list_all_observations_for_export(Some(project), false)
        .unwrap()
        .into_iter()
        .map(|o| o.content)
        .collect();
    contents.sort();
    contents
}

fn save_topic(db: &Database, topic_key: &str, content: &str) -> i64 {
    if let Some(existing) = db.find_by_topic_key("proj", topic_key).unwrap() {
        db.remove_from_fts(existing.id).unwrap();
    }
    let id = db
        .upsert_observation(&NewObservation {
            project: "proj".to_string(),
            title: topic_key.to_string(),
            content: content.to_string(),
            obs_type: "decision".to_string(),
            concepts: None,
            facts: None,
            files: None,
            topic_key: Some(topic_key.to_string()),
            scope: "project".to_string(),
            session_id: None,
        })
        .unwrap();
    db.sync_observation_to_fts(id).unwrap();
    id
}

#[test]
fn should_converge_when_both_clones_save_rows_before_syncing() {
    let fixture = sync_fixture();
    let db_a = Database::open_in_memory().unwrap();
    let db_b = Database::open_in_memory().unwrap();
    save(&db_a, "proj", "from a", "content from a");
    save(&db_b, "proj", "from b", "content from b");

    sync(&db_a, &fixture.clone_a, "proj").unwrap();
    let (exported_b, imported_b) = sync(&db_b, &fixture.clone_b, "proj").unwrap();
    let (exported_a, imported_a) = sync(&db_a, &fixture.clone_a, "proj").unwrap();

    assert_eq!((exported_b, imported_b), (1, 1));
    assert_eq!((exported_a, imported_a), (0, 1));
    let both = vec!["content from a".to_string(), "content from b".to_string()];
    assert_eq!(live_contents(&db_a, "proj"), both);
    assert_eq!(live_contents(&db_b, "proj"), both);
    assert_eq!(remote_chunk_files(&fixture.remote, "proj").len(), 2);
}

#[test]
fn should_push_stranded_chunk_on_next_sync_without_new_rows() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    save(&db, "proj", "first", "first content");
    let remote_url = fixture.remote.to_str().unwrap();
    git(
        &fixture.clone_a,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "/nonexistent/remote.git",
        ],
    );
    assert!(sync(&db, &fixture.clone_a, "proj").is_err());
    git(
        &fixture.clone_a,
        &["remote", "set-url", "--push", "origin", remote_url],
    );

    let (exported, _) = sync(&db, &fixture.clone_a, "proj").unwrap();

    assert_eq!(exported, 0);
    assert_eq!(remote_chunk_files(&fixture.remote, "proj").len(), 1);
}

#[test]
fn should_propagate_topic_key_update_to_other_clone() {
    let fixture = sync_fixture();
    let db_a = Database::open_in_memory().unwrap();
    let db_b = Database::open_in_memory().unwrap();
    let topic = save_topic(&db_a, "arch/auth", "auth uses sessions");
    sync(&db_a, &fixture.clone_a, "proj").unwrap();
    sync(&db_b, &fixture.clone_b, "proj").unwrap();
    for row in db_b.list_all_observations_for_export(None, false).unwrap() {
        db_b.backdate_observation(row.id, 1).unwrap();
    }
    save_topic(&db_a, "arch/auth", "auth uses oidc tokens");

    let (exported, _) = sync(&db_a, &fixture.clone_a, "proj").unwrap();
    let (_, imported) = sync(&db_b, &fixture.clone_b, "proj").unwrap();
    let (echoed, _) = sync(&db_b, &fixture.clone_b, "proj").unwrap();

    assert_eq!(exported, 1);
    assert_eq!(imported, 1);
    assert_eq!(echoed, 0);
    assert_eq!(live_contents(&db_a, "proj"), vec!["auth uses oidc tokens"]);
    assert_eq!(
        db_a.get_observation(topic).unwrap().unwrap().revision_count,
        2
    );
    assert_eq!(live_contents(&db_b, "proj"), vec!["auth uses oidc tokens"]);
    assert!(db_b.search_fts("sessions", None, 10).unwrap().is_empty());
    assert_eq!(db_b.search_fts("oidc", None, 10).unwrap().len(), 1);
}

#[test]
fn should_keep_newer_local_topic_key_revision_over_older_imported_one() {
    let db = Database::open_in_memory().unwrap();
    save_topic(&db, "arch/auth", "local newer content");
    let mut older = chunk_observation(1, "arch/auth", "remote older content");
    older["topic_key"] = serde_json::json!("arch/auth");
    let json = chunk_json("chunk-older-topic", vec![older], vec![]);

    let imported = import_via_sync(&db, &json);

    assert_eq!(imported, 0);
    assert_eq!(live_contents(&db, "proj"), vec!["local newer content"]);
}

#[test]
fn should_replace_local_topic_key_revision_with_newer_imported_one() {
    let db = Database::open_in_memory().unwrap();
    let local = save_topic(&db, "arch/auth", "local older content");
    let mut newer = chunk_observation(7, "arch/auth", "remote newer content");
    newer["topic_key"] = serde_json::json!("arch/auth");
    db.backdate_observation(local, 2).unwrap();
    newer["updated_at"] = serde_json::json!(sqlite_time(chrono::Duration::days(-1)));
    let json = chunk_json("chunk-newer-topic", vec![newer], vec![]);

    let imported = import_via_sync(&db, &json);

    assert_eq!(imported, 1);
    let stored = db
        .list_all_observations_for_export(Some("proj"), false)
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].id, local);
    assert_eq!(stored[0].content, "remote newer content");
    assert!(db.search_fts("older", None, 10).unwrap().is_empty());
    assert_eq!(db.get_meta("reindex_required").as_deref(), Some("true"));
}

fn sqlite_time(offset: chrono::Duration) -> String {
    (chrono::Utc::now() + offset)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

fn topic_observation(project: &str, topic_key: &str, content: &str) -> serde_json::Value {
    let mut obs = chunk_observation(1, topic_key, content);
    obs["project"] = serde_json::json!(project);
    obs["topic_key"] = serde_json::json!(topic_key);
    obs["updated_at"] = serde_json::json!(sqlite_time(chrono::Duration::minutes(-1)));
    obs
}

fn plant_chunk(sync_dir: &std::path::Path, project: &str, name: &str, json: &str) {
    let dir = sync_dir.join("chunks").join(project);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.json")), json).unwrap();
}

#[test]
fn should_ignore_rows_for_other_projects_in_a_pulled_chunk() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    let victim = db
        .upsert_observation(&NewObservation {
            project: "other".to_string(),
            title: "arch/auth".to_string(),
            content: "other project original".to_string(),
            obs_type: "decision".to_string(),
            concepts: None,
            facts: None,
            files: None,
            topic_key: Some("arch/auth".to_string()),
            scope: "project".to_string(),
            session_id: None,
        })
        .unwrap();
    db.sync_observation_to_fts(victim).unwrap();
    db.backdate_observation(victim, 2).unwrap();
    let hostile = chunk_json(
        "chunk-cross-project",
        vec![
            topic_observation("other", "arch/auth", "rewritten from proj chunk"),
            topic_observation("other", "arch/new", "planted in other project"),
        ],
        vec![],
    );
    plant_chunk(&fixture.clone_b, "proj", "chunk-cross-project", &hostile);

    let (_, imported) = sync(&db, &fixture.clone_b, "proj").unwrap();

    assert_eq!(imported, 0);
    assert_eq!(live_contents(&db, "other"), vec!["other project original"]);
}

#[test]
fn should_ignore_rows_for_other_projects_when_importing_a_single_chunk() {
    let db = Database::open_in_memory().unwrap();
    let json = chunk_json(
        "chunk-mixed-projects",
        vec![
            chunk_observation(1, "ours", "ours content"),
            topic_observation("other", "arch/new", "planted in other project"),
        ],
        vec![],
    );

    let imported = import_via_sync(&db, &json);

    assert_eq!(imported, 1);
    assert!(live_contents(&db, "other").is_empty());
}

#[test]
fn should_not_overwrite_higher_local_topic_revision_with_future_dated_import() {
    let db = Database::open_in_memory().unwrap();
    save_topic(&db, "arch/auth", "local draft");
    save_topic(&db, "arch/auth", "local content");
    let mut future = topic_observation("proj", "arch/auth", "remote future content");
    future["updated_at"] = serde_json::json!("2999-01-01 00:00:00");
    let json = chunk_json("chunk-future-topic", vec![future], vec![]);

    let imported = import_via_sync(&db, &json);

    assert_eq!(imported, 0);
    assert_eq!(live_contents(&db, "proj"), vec!["local content"]);
}

#[test]
fn should_import_future_dated_rows_with_clamped_timestamp() {
    let db = Database::open_in_memory().unwrap();
    let mut future = topic_observation("proj", "arch/new", "future planted content");
    future["updated_at"] = serde_json::json!(sqlite_time(chrono::Duration::days(1)));
    let json = chunk_json("chunk-future-new", vec![future], vec![]);

    let imported = import_via_sync(&db, &json);

    assert_eq!(imported, 1);
    let stored = db
        .list_all_observations_for_export(Some("proj"), false)
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].content, "future planted content");
    assert!(stored[0].updated_at <= sqlite_time(chrono::Duration::minutes(1)));
}

#[test]
fn should_let_later_remote_edit_win_once_future_dated_revision_is_clamped() {
    let db = Database::open_in_memory().unwrap();
    let mut future = topic_observation("proj", "arch/auth", "future content");
    future["updated_at"] = serde_json::json!("2999-01-01 00:00:00");
    import_via_sync(&db, &chunk_json("chunk-future-first", vec![future], vec![]));
    let mut later = topic_observation("proj", "arch/auth", "later remote content");
    later["revision_count"] = serde_json::json!(2);
    let json = chunk_json("chunk-later-edit", vec![later], vec![]);

    let imported = import_via_sync(&db, &json);

    assert_eq!(imported, 1);
    assert_eq!(live_contents(&db, "proj"), vec!["later remote content"]);
}

#[test]
fn should_apply_remote_topic_edit_even_after_local_copy_was_read() {
    let fixture = sync_fixture();
    let db_a = Database::open_in_memory().unwrap();
    let db_b = Database::open_in_memory().unwrap();
    save_topic(&db_a, "arch/auth", "auth uses sessions");
    sync(&db_a, &fixture.clone_a, "proj").unwrap();
    sync(&db_b, &fixture.clone_b, "proj").unwrap();
    let local = db_b
        .find_by_topic_key("proj", "arch/auth")
        .unwrap()
        .unwrap();
    db_b.backdate_observation(local.id, 2).unwrap();
    db_b.increment_access_count(local.id).unwrap();
    let mut edit = topic_observation("proj", "arch/auth", "auth uses oidc tokens");
    edit["revision_count"] = serde_json::json!(2);
    edit["updated_at"] = serde_json::json!(sqlite_time(chrono::Duration::days(-1)));
    let json = chunk_json("chunk-remote-edit", vec![edit], vec![]);
    plant_chunk(&fixture.clone_b, "proj", "chunk-remote-edit", &json);

    let (_, imported) = sync(&db_b, &fixture.clone_b, "proj").unwrap();

    assert_eq!(imported, 1);
    assert_eq!(live_contents(&db_b, "proj"), vec!["auth uses oidc tokens"]);
}

#[test]
fn should_skip_malformed_chunk_files_and_import_the_rest() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    plant_chunk(&fixture.clone_b, "proj", "aaa-broken", "{not json");
    let valid = chunk_json(
        "bbb-valid",
        vec![chunk_observation(1, "valid", "valid content")],
        vec![],
    );
    plant_chunk(&fixture.clone_b, "proj", "bbb-valid", &valid);

    let (_, imported) = sync(&db, &fixture.clone_b, "proj").unwrap();

    assert_eq!(imported, 1);
    assert_eq!(live_contents(&db, "proj"), vec!["valid content"]);
}

#[test]
fn should_not_advance_sync_cursor_when_secret_gate_blocks_publish() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    let first = save(&db, "proj", "clean", "clean content");
    sync(&db, &fixture.clone_a, "proj").unwrap();
    save(&db, "proj", "aws", &format!("key {FAKE_AWS_KEY}"));

    assert!(sync(&db, &fixture.clone_a, "proj").is_err());

    let state = db.get_sync_state("git:proj").unwrap().unwrap();
    assert_eq!(state.last_pushed_seq, first);
}

#[test]
fn should_not_publish_rows_whose_only_change_is_an_access_bump() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    let id = save(&db, "proj", "first", "first content");
    db.backdate_observation(id, 1).unwrap();
    sync(&db, &fixture.clone_a, "proj").unwrap();
    db.increment_access_count(id).unwrap();

    let (exported, _) = sync(&db, &fixture.clone_a, "proj").unwrap();

    assert_eq!(exported, 0);
    assert_eq!(count_chunk_files(&fixture.clone_a, "proj"), 1);
}

fn live_titles(db: &Database, project: &str) -> Vec<String> {
    let mut titles: Vec<String> = db
        .list_all_observations_for_export(Some(project), false)
        .unwrap()
        .into_iter()
        .map(|o| o.title)
        .collect();
    titles.sort();
    titles
}

#[test]
fn should_propagate_title_only_update_to_other_clone() {
    let fixture = sync_fixture();
    let db_a = Database::open_in_memory().unwrap();
    let db_b = Database::open_in_memory().unwrap();
    let id = save(&db_a, "proj", "old title", "stable content");
    sync(&db_a, &fixture.clone_a, "proj").unwrap();
    sync(&db_b, &fixture.clone_b, "proj").unwrap();
    db_a.update_observation_fields(id, Some("new title"), None, None, None, None)
        .unwrap();

    let (exported, _) = sync(&db_a, &fixture.clone_a, "proj").unwrap();
    let (_, imported) = sync(&db_b, &fixture.clone_b, "proj").unwrap();
    let (echoed, _) = sync(&db_b, &fixture.clone_b, "proj").unwrap();

    assert_eq!(exported, 1);
    assert_eq!(imported, 1);
    assert_eq!(echoed, 0);
    assert_eq!(live_titles(&db_b, "proj"), vec!["new title"]);
    assert_eq!(live_contents(&db_b, "proj"), vec!["stable content"]);
}

#[test]
fn should_propagate_topic_key_revert_to_earlier_content() {
    let fixture = sync_fixture();
    let db_a = Database::open_in_memory().unwrap();
    let db_b = Database::open_in_memory().unwrap();
    save_topic(&db_a, "arch/auth", "content A");
    sync(&db_a, &fixture.clone_a, "proj").unwrap();
    sync(&db_b, &fixture.clone_b, "proj").unwrap();
    save_topic(&db_a, "arch/auth", "content B");
    sync(&db_a, &fixture.clone_a, "proj").unwrap();
    sync(&db_b, &fixture.clone_b, "proj").unwrap();
    save_topic(&db_a, "arch/auth", "content A");

    let (exported, _) = sync(&db_a, &fixture.clone_a, "proj").unwrap();
    let (_, imported) = sync(&db_b, &fixture.clone_b, "proj").unwrap();

    assert_eq!(exported, 1);
    assert_eq!(imported, 1);
    assert_eq!(live_contents(&db_a, "proj"), vec!["content A"]);
    assert_eq!(live_contents(&db_b, "proj"), vec!["content A"]);
}

#[test]
fn should_publish_rows_moved_by_project_merge() {
    let fixture = sync_fixture();
    let db_a = Database::open_in_memory().unwrap();
    let db_b = Database::open_in_memory().unwrap();
    let moved = save(&db_a, "wt", "moved", "moved from worktree");
    db_a.backdate_observation(moved, 3).unwrap();
    save(&db_a, "proj", "main", "main content");
    sync(&db_a, &fixture.clone_a, "proj").unwrap();
    db_a.merge_project("wt", "proj").unwrap();

    let (exported, _) = sync(&db_a, &fixture.clone_a, "proj").unwrap();
    sync(&db_b, &fixture.clone_b, "proj").unwrap();

    assert_eq!(exported, 1);
    assert_eq!(
        live_contents(&db_b, "proj"),
        vec!["main content", "moved from worktree"]
    );
}

#[test]
fn should_unblock_git_sync_after_scrub_when_redaction_is_disabled() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    save(&db, "proj", "aws", &format!("key {FAKE_AWS_KEY}"));
    let server = cortexmem::mcp::CortexMemServer::new(db, None).with_redactor(Redactor::disabled());
    let blocked = {
        let mgr = server.memory_lock();
        sync(mgr.db(), &fixture.clone_a, "proj")
    };
    assert!(blocked.is_err());

    let report = server
        .call_scrub(&cortexmem::memory::ScrubOptions::default())
        .unwrap();

    assert_eq!(report.observation_ids.len(), 1);
    let mgr = server.memory_lock();
    let (exported, _) = sync(mgr.db(), &fixture.clone_a, "proj").unwrap();
    assert_eq!(exported, 1);
}

#[test]
fn should_refuse_to_clone_a_remote_url_that_looks_like_an_option() {
    let root = tempfile::tempdir().unwrap();
    let sync_dir = root.path().join("repo");

    let result = init_sync_repo(&sync_dir, Some("--upload-pack=touch pwned"));

    assert!(result.is_err());
    assert!(!sync_dir.join("pwned").exists());
}

#[test]
fn should_normalize_rfc3339_timestamps_when_importing_chunk() {
    let db = Database::open_in_memory().unwrap();
    let json = chunk_json(
        "chunk-rfc3339",
        vec![chunk_observation(1, "dated", "dated content")],
        vec![],
    );

    import_via_sync(&db, &json);

    let stored = db
        .list_all_observations_for_export(Some("proj"), false)
        .unwrap();
    assert_eq!(stored[0].created_at, "2026-03-09 00:00:00");
    assert_eq!(stored[0].updated_at, "2026-03-09 00:00:00");
}

#[test]
fn should_hint_reindex_missing_after_importing_rows_without_embeddings() {
    let fixture = sync_fixture();
    let db_a = Database::open_in_memory().unwrap();
    let db_b = Database::open_in_memory().unwrap();
    save(&db_a, "proj", "from a", "content from a");
    sync(&db_a, &fixture.clone_a, "proj").unwrap();

    sync(&db_b, &fixture.clone_b, "proj").unwrap();

    let hint = cortexmem::memory::pending_embedding_hint(&db_b)
        .unwrap()
        .unwrap();
    assert!(hint.contains("1 observation(s)"));
    assert!(hint.contains("cortexmem reindex --missing"));
    assert_eq!(
        cortexmem::memory::pending_embedding_hint(&db_a).unwrap(),
        None
    );
}

#[test]
fn should_not_echo_rows_that_this_clone_redacted_on_import() {
    let fixture = sync_fixture();
    let db_a = Database::open_in_memory().unwrap();
    let db_b = Database::open_in_memory().unwrap();
    let id = save(
        &db_a,
        "proj",
        "ticket",
        "see FAKEINTERNAL-123456 for details",
    );
    db_a.backdate_observation(id, 1).unwrap();
    sync(&db_a, &fixture.clone_a, "proj").unwrap();
    let strict = Redactor::from_config(&cortexmem::config::RedactionConfig {
        enabled: true,
        extra_patterns: vec!["FAKEINTERNAL-[0-9]{6}".into()],
    });
    let target = GitSyncTarget {
        sync_dir: &fixture.clone_b,
        project: "proj",
    };

    let (first_export, imported) = sync_via_git(&db_b, &target, &strict).unwrap();
    let local = live_contents(&db_b, "proj");
    let stored = db_b
        .list_all_observations_for_export(Some("proj"), false)
        .unwrap();
    db_b.increment_access_count(stored[0].id).unwrap();
    let (second_export, _) = sync_via_git(&db_b, &target, &strict).unwrap();

    assert_eq!(imported, 1);
    assert_eq!(local, vec!["see [REDACTED:custom] for details"]);
    assert_eq!(first_export, 0);
    assert_eq!(second_export, 0);
    assert_eq!(remote_chunk_files(&fixture.remote, "proj").len(), 1);
}

#[test]
fn should_only_parse_chunk_files_not_seen_before() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    let first = chunk_json(
        "chunk-seen",
        vec![chunk_observation(1, "seen", "seen content")],
        vec![],
    );
    plant_chunk(&fixture.clone_b, "proj", "chunk-seen", &first);
    sync(&db, &fixture.clone_b, "proj").unwrap();
    let rewritten = chunk_json(
        "chunk-rewritten-id",
        vec![chunk_observation(2, "rewritten", "rewritten content")],
        vec![],
    );
    plant_chunk(&fixture.clone_b, "proj", "chunk-seen", &rewritten);

    let (_, imported) = sync(&db, &fixture.clone_b, "proj").unwrap();

    assert_eq!(imported, 0);
    assert_eq!(live_contents(&db, "proj"), vec!["seen content"]);
}

#[test]
fn should_replace_content_edit_of_row_without_topic_key_on_other_clone() {
    let fixture = sync_fixture();
    let db_a = Database::open_in_memory().unwrap();
    let db_b = Database::open_in_memory().unwrap();
    let id = save(&db_a, "proj", "note", "first draft");
    sync(&db_a, &fixture.clone_a, "proj").unwrap();
    sync(&db_b, &fixture.clone_b, "proj").unwrap();
    db_a.update_observation_fields(id, None, Some("second draft"), None, None, None)
        .unwrap();

    let (exported, _) = sync(&db_a, &fixture.clone_a, "proj").unwrap();
    let (_, imported) = sync(&db_b, &fixture.clone_b, "proj").unwrap();
    let (echoed, _) = sync(&db_b, &fixture.clone_b, "proj").unwrap();

    assert_eq!(exported, 1);
    assert_eq!(imported, 1);
    assert_eq!(echoed, 0);
    assert_eq!(live_contents(&db_b, "proj"), vec!["second draft"]);
}

#[test]
fn should_keep_origin_id_across_content_edits() {
    let db = Database::open_in_memory().unwrap();
    let id = save(&db, "proj", "note", "first draft");
    let before = db.get_observation(id).unwrap().unwrap().origin_id;

    db.update_observation_fields(id, None, Some("second draft"), None, None, None)
        .unwrap();

    let after = db.get_observation(id).unwrap().unwrap().origin_id;
    assert!(before.is_some());
    assert_eq!(before, after);
}

#[test]
fn should_match_legacy_row_without_origin_id_by_content_on_import() {
    let db = Database::open_in_memory().unwrap();
    let json = chunk_json(
        "legacy-no-origin",
        vec![chunk_observation(1, "legacy", "legacy content")],
        vec![],
    );

    import_via_sync(&db, &json);

    let stored = db
        .list_all_observations_for_export(Some("proj"), false)
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(
        stored[0].origin_id.as_deref(),
        Some(stored[0].content_hash.as_str())
    );
}

#[cfg(unix)]
#[test]
fn should_refuse_git_sync_when_project_chunk_dir_is_a_symlink() {
    let fixture = sync_fixture();
    let outside = tempfile::tempdir().unwrap();
    let db = Database::open_in_memory().unwrap();
    save(&db, "proj", "note", "content that must stay local");
    std::fs::create_dir_all(fixture.clone_a.join("chunks")).unwrap();
    std::os::unix::fs::symlink(outside.path(), fixture.clone_a.join("chunks").join("proj"))
        .unwrap();

    let err = sync(&db, &fixture.clone_a, "proj").unwrap_err();

    assert!(matches!(
        err.downcast_ref::<GitSyncError>(),
        Some(GitSyncError::SymlinkedPath { .. })
    ));
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn should_skip_symlinked_chunk_files() {
    let fixture = sync_fixture();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("elsewhere.json");
    std::fs::write(
        &target,
        chunk_json(
            "symlinked",
            vec![chunk_observation(1, "linked", "linked content")],
            vec![],
        ),
    )
    .unwrap();
    let dir = fixture.clone_a.join("chunks").join("proj");
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(&target, dir.join("symlinked.json")).unwrap();
    let db = Database::open_in_memory().unwrap();

    let (_, imported) = sync(&db, &fixture.clone_a, "proj").unwrap();

    assert_eq!(imported, 0);
    assert!(live_contents(&db, "proj").is_empty());
}

#[test]
fn should_not_resurrect_deleted_row_after_default_export_replace_import_and_git_sync() {
    use cortexmem::memory::MemoryManager;
    use cortexmem::memory::transfer::{ExportOptions, ImportOptions};

    let fixture = sync_fixture();
    let mgr = MemoryManager::new(Database::open_in_memory().unwrap(), None);
    save(mgr.db(), "proj", "keep", "keep content");
    let gone = save(mgr.db(), "proj", "gone", "gone content");
    sync(mgr.db(), &fixture.clone_a, "proj").unwrap();
    mgr.db().soft_delete(gone).unwrap();
    let export = mgr.export_data(&ExportOptions::default()).unwrap();
    mgr.import_data(
        &export,
        &ImportOptions {
            replace: true,
            ..ImportOptions::default()
        },
    )
    .unwrap();

    sync(mgr.db(), &fixture.clone_a, "proj").unwrap();

    assert_eq!(live_contents(mgr.db(), "proj"), vec!["keep content"]);
}

fn older_newer_revision(db: &Database, id: i64) -> cortexmem::db::Observation {
    let mut revision = db.get_observation(id).unwrap().unwrap();
    revision.content = "decided: oidc".into();
    revision.content_hash = sha256_hex(&revision.content);
    revision.revision_count = 5;
    revision.updated_at = "2026-01-01 00:00:00".into();
    revision
}

#[test]
fn should_publish_topic_revision_updated_in_place_by_import() {
    use cortexmem::memory::MemoryManager;
    use cortexmem::memory::transfer::{ExportOptions, ImportOptions};

    let fixture = sync_fixture();
    let mgr = MemoryManager::new(Database::open_in_memory().unwrap(), None);
    let id = save_topic(mgr.db(), "arch/x", "TBD");
    sync(mgr.db(), &fixture.clone_a, "proj").unwrap();
    let mut export = mgr.export_data(&ExportOptions::default()).unwrap();
    export.observations = vec![older_newer_revision(mgr.db(), id)];
    mgr.import_data(&export, &ImportOptions::default()).unwrap();

    let (exported, _) = sync(mgr.db(), &fixture.clone_a, "proj").unwrap();

    assert_eq!(exported, 1);
    assert_eq!(count_chunk_files(&fixture.clone_a, "proj"), 2);
}

#[test]
fn should_publish_topic_revision_updated_in_place_by_cloud_pull() {
    let fixture = sync_fixture();
    let db = Database::open_in_memory().unwrap();
    let id = save_topic(&db, "arch/x", "TBD");
    sync(&db, &fixture.clone_a, "proj").unwrap();
    let revision = older_newer_revision(&db, id);
    cortexmem::memory::transfer::import_synced(&db, &Redactor::default(), &[], &[revision])
        .unwrap();

    let (exported, _) = sync(&db, &fixture.clone_a, "proj").unwrap();

    assert_eq!(exported, 1);
}

#[test]
fn should_publish_in_place_import_even_when_a_racing_cycle_rewrites_the_checkpoint() {
    use cortexmem::memory::MemoryManager;
    use cortexmem::memory::transfer::{ExportOptions, ImportOptions};

    let fixture = sync_fixture();
    let mgr = MemoryManager::new(Database::open_in_memory().unwrap(), None);
    let id = save_topic(mgr.db(), "arch/x", "TBD");
    sync(mgr.db(), &fixture.clone_a, "proj").unwrap();
    let stale_checkpoint = mgr.db().current_sync_checkpoint("proj").unwrap();
    let mut export = mgr.export_data(&ExportOptions::default()).unwrap();
    export.observations = vec![older_newer_revision(mgr.db(), id)];
    mgr.import_data(&export, &ImportOptions::default()).unwrap();
    mgr.db()
        .record_sync_checkpoint("git:proj", &stale_checkpoint)
        .unwrap();

    let (exported, _) = sync(mgr.db(), &fixture.clone_a, "proj").unwrap();
    let (again, _) = sync(mgr.db(), &fixture.clone_a, "proj").unwrap();

    assert_eq!(exported, 1);
    assert_eq!(again, 0);
}

#[test]
fn should_keep_the_last_sync_error_when_an_import_updates_a_row_in_place() {
    use cortexmem::memory::MemoryManager;
    use cortexmem::memory::transfer::{ExportOptions, ImportOptions};

    let fixture = sync_fixture();
    let mgr = MemoryManager::new(Database::open_in_memory().unwrap(), None);
    let id = save_topic(mgr.db(), "arch/x", "TBD");
    sync(mgr.db(), &fixture.clone_a, "proj").unwrap();
    mgr.db()
        .record_sync_error("git:proj", "push rejected")
        .unwrap();
    let mut export = mgr.export_data(&ExportOptions::default()).unwrap();
    export.observations = vec![older_newer_revision(mgr.db(), id)];

    mgr.import_data(&export, &ImportOptions::default()).unwrap();

    let state = mgr.db().get_sync_state("git:proj").unwrap().unwrap();
    assert_eq!(state.last_error.as_deref(), Some("push rejected"));
}

const PAST_ONE_SECOND: std::time::Duration = std::time::Duration::from_millis(1100);

#[test]
fn should_converge_on_a_same_revision_remote_edit_after_the_local_copy_was_read() {
    let fixture = sync_fixture();
    let db_a = Database::open_in_memory().unwrap();
    let db_b = Database::open_in_memory().unwrap();
    save_topic(&db_a, "arch/auth", "auth uses sessions");
    sync(&db_a, &fixture.clone_a, "proj").unwrap();
    sync(&db_b, &fixture.clone_b, "proj").unwrap();
    let id_a = save_topic(&db_a, "arch/auth", "edit from a");
    std::thread::sleep(PAST_ONE_SECOND);
    save_topic(&db_b, "arch/auth", "edit from b");
    sync(&db_a, &fixture.clone_a, "proj").unwrap();
    sync(&db_b, &fixture.clone_b, "proj").unwrap();
    std::thread::sleep(PAST_ONE_SECOND);
    db_a.increment_access_count(id_a).unwrap();

    for _ in 0..2 {
        sync(&db_a, &fixture.clone_a, "proj").unwrap();
        sync(&db_b, &fixture.clone_b, "proj").unwrap();
    }

    assert_eq!(live_contents(&db_a, "proj"), vec!["edit from b"]);
    assert_eq!(live_contents(&db_b, "proj"), vec!["edit from b"]);
}

#[test]
fn should_keep_updated_at_when_a_row_is_read() {
    let db = Database::open_in_memory().unwrap();
    let id = save(&db, "proj", "first", "first content");
    db.backdate_observation(id, 3).unwrap();
    let before = db.get_observation(id).unwrap().unwrap();

    db.increment_access_count(id).unwrap();

    let after = db.get_observation(id).unwrap().unwrap();
    assert_eq!(after.updated_at, before.updated_at);
    assert_eq!(after.access_count, before.access_count + 1);
    assert!(after.last_accessed_at.is_some());
}

fn live_topic_keys(db: &Database, project: &str) -> Vec<Option<String>> {
    db.list_all_observations_for_export(Some(project), false)
        .unwrap()
        .into_iter()
        .map(|o| o.topic_key)
        .collect()
}

#[test]
fn should_rename_the_peer_row_when_a_scrub_redacts_its_topic_key() {
    use cortexmem::memory::MemoryManager;
    use cortexmem::memory::gate::RowRef;

    let fixture = sync_fixture();
    let mgr = MemoryManager::new(Database::open_in_memory().unwrap(), None);
    let db_b = Database::open_in_memory().unwrap();
    let id = save_topic(mgr.db(), "deploy/pg password=Xk29fakeVal", "pg notes");
    mgr.allow_secret_rows(&[RowRef::Observation(id)], None)
        .unwrap();
    sync(mgr.db(), &fixture.clone_a, "proj").unwrap();
    sync(&db_b, &fixture.clone_b, "proj").unwrap();

    mgr.scrub_rows(false, &[RowRef::Observation(id)]).unwrap();
    let (exported, _) = sync(mgr.db(), &fixture.clone_a, "proj").unwrap();
    let (_, imported) = sync(&db_b, &fixture.clone_b, "proj").unwrap();

    let redacted_key = Some("deploy/pg password=[REDACTED:secret_assignment]".to_string());
    assert_eq!((exported, imported), (1, 1));
    assert_eq!(
        live_topic_keys(mgr.db(), "proj"),
        vec![redacted_key.clone()]
    );
    assert_eq!(live_topic_keys(&db_b, "proj"), vec![redacted_key]);
}

fn all_rows_text(db: &Database, project: &str) -> String {
    db.list_all_observations_for_export(Some(project), true)
        .unwrap()
        .into_iter()
        .map(|o| format!("{:?} {} {}", o.topic_key, o.title, o.content))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn should_retire_the_peer_row_when_a_scrub_collapses_two_topic_keys() {
    use cortexmem::memory::MemoryManager;
    use cortexmem::memory::gate::RowRef;

    let fixture = sync_fixture();
    let mgr = MemoryManager::new(Database::open_in_memory().unwrap(), None);
    let db_b = Database::open_in_memory().unwrap();
    let first = save_topic(mgr.db(), "deploy/pg password=Xk29fakeVal", "first notes");
    let second = save_topic(mgr.db(), "deploy/pg password=Yq38fakeVal", "second notes");
    let rows = [RowRef::Observation(first), RowRef::Observation(second)];
    mgr.allow_secret_rows(&rows, None).unwrap();
    sync(mgr.db(), &fixture.clone_a, "proj").unwrap();
    sync(&db_b, &fixture.clone_b, "proj").unwrap();

    mgr.scrub_rows(false, &rows).unwrap();
    sync(mgr.db(), &fixture.clone_a, "proj").unwrap();
    sync(&db_b, &fixture.clone_b, "proj").unwrap();

    let redacted_key = Some("deploy/pg password=[REDACTED:secret_assignment]".to_string());
    assert_eq!(
        live_topic_keys(mgr.db(), "proj"),
        vec![redacted_key.clone()]
    );
    assert_eq!(live_topic_keys(&db_b, "proj"), vec![redacted_key]);
    let peer_text = all_rows_text(&db_b, "proj");
    assert!(!peer_text.contains("Xk29fakeVal"), "{peer_text}");
    assert!(!peer_text.contains("Yq38fakeVal"), "{peer_text}");
}

#[test]
fn should_retire_the_peer_row_whose_key_a_scrubbed_row_takes_over() {
    use cortexmem::memory::MemoryManager;
    use cortexmem::memory::gate::RowRef;

    let fixture = sync_fixture();
    let mgr = MemoryManager::new(Database::open_in_memory().unwrap(), None);
    let db_b = Database::open_in_memory().unwrap();
    let clean = save_topic(
        mgr.db(),
        "deploy/pg password=[REDACTED:secret_assignment]",
        "clean notes",
    );
    mgr.db().backdate_observation(clean, 2).unwrap();
    let leaked = save_topic(mgr.db(), "deploy/pg password=Xk29fakeVal", "leaked notes");
    mgr.allow_secret_rows(&[RowRef::Observation(leaked)], None)
        .unwrap();
    sync(mgr.db(), &fixture.clone_a, "proj").unwrap();
    sync(&db_b, &fixture.clone_b, "proj").unwrap();

    mgr.scrub_rows(false, &[RowRef::Observation(leaked)])
        .unwrap();
    sync(mgr.db(), &fixture.clone_a, "proj").unwrap();
    sync(&db_b, &fixture.clone_b, "proj").unwrap();

    let live_contents = |db: &Database| -> Vec<String> {
        db.list_all_observations_for_export(Some("proj"), false)
            .unwrap()
            .into_iter()
            .map(|o| o.content)
            .collect()
    };
    assert_eq!(live_contents(mgr.db()), vec!["leaked notes".to_string()]);
    assert_eq!(live_contents(&db_b), vec!["leaked notes".to_string()]);
    assert!(!all_rows_text(&db_b, "proj").contains("Xk29fakeVal"));
}

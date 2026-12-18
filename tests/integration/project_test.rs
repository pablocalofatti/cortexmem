use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::Command;

use cortexmem::config::Config;
use cortexmem::db::{Database, NewObservation};
use cortexmem::mcp::CortexMemServer;
use cortexmem::project::{ProjectAliases, detect_project_in};
use tempfile::{NamedTempFile, TempDir};

fn aliases(pairs: &[(&str, &str)]) -> ProjectAliases {
    let map: BTreeMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    ProjectAliases::new(&map)
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=Test",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );
}

fn repo_with_commit(parent: &Path, name: &str) -> std::path::PathBuf {
    let repo = parent.join(name);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
    repo
}

fn insert(db: &Database, project: &str, title: &str, content: &str) -> i64 {
    let id = db
        .insert_observation(&NewObservation {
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
        })
        .unwrap();
    db.sync_observation_to_fts(id).unwrap();
    id
}

#[test]
fn should_resolve_exact_alias() {
    let aliases = aliases(&[("api", "legal_contracts_api")]);

    assert_eq!(aliases.resolve("api"), Some("legal_contracts_api"));
    assert_eq!(aliases.resolve("api2"), None);
}

#[test]
fn should_resolve_star_and_question_mark_globs() {
    let aliases = aliases(&[(".wt-api-*", "legal_contracts_api"), ("app-?", "app")]);

    assert_eq!(aliases.resolve(".wt-api-279"), Some("legal_contracts_api"));
    assert_eq!(aliases.resolve(".wt-api-"), Some("legal_contracts_api"));
    assert_eq!(aliases.resolve("app-1"), Some("app"));
    assert_eq!(aliases.resolve("app-12"), None);
    assert_eq!(aliases.resolve(".wt-internofe-246"), None);
}

#[test]
fn should_prefer_exact_alias_over_glob_and_longer_glob_over_shorter() {
    let aliases = aliases(&[
        (".wt-*", "generic"),
        (".wt-api-*", "legal_contracts_api"),
        (".wt-api-special", "special"),
    ]);

    assert_eq!(aliases.resolve(".wt-api-special"), Some("special"));
    assert_eq!(aliases.resolve(".wt-api-1"), Some("legal_contracts_api"));
    assert_eq!(aliases.resolve(".wt-bff-1"), Some("generic"));
}

#[test]
fn should_return_name_unchanged_when_no_alias_matches() {
    let aliases = aliases(&[(".wt-api-*", "legal_contracts_api")]);

    assert_eq!(aliases.canonicalize("cortexmem"), "cortexmem");
    assert_eq!(aliases.canonicalize(".wt-api-9"), "legal_contracts_api");
}

#[test]
fn should_parse_project_aliases_from_config() {
    let mut f = NamedTempFile::new().unwrap();
    writeln!(f, "[projects.aliases]").unwrap();
    writeln!(f, "\".wt-api-*\" = \"legal_contracts_api\"").unwrap();

    let config = Config::load_from_path(Some(f.path()));

    assert_eq!(
        config.projects.aliases.get(".wt-api-*").map(String::as_str),
        Some("legal_contracts_api")
    );
}

#[test]
fn should_default_to_no_project_aliases() {
    let config = Config::load_from_path(None);

    assert!(config.projects.aliases.is_empty());
}

#[test]
fn should_use_directory_name_when_not_inside_git_repo() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("plain-dir");
    std::fs::create_dir_all(&dir).unwrap();

    let project = detect_project_in(&dir, &ProjectAliases::default());

    assert_eq!(project, "plain-dir");
}

#[test]
fn should_apply_alias_to_directory_name_when_not_inside_git_repo() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("scratch-42");
    std::fs::create_dir_all(&dir).unwrap();

    let project = detect_project_in(&dir, &aliases(&[("scratch-*", "scratch")]));

    assert_eq!(project, "scratch");
}

#[test]
fn should_use_repo_name_from_main_worktree() {
    let tmp = TempDir::new().unwrap();
    let repo = repo_with_commit(tmp.path(), "legal_contracts_api");
    let nested = repo.join("src").join("deep");
    std::fs::create_dir_all(&nested).unwrap();

    let at_root = detect_project_in(&repo, &ProjectAliases::default());
    let in_subdir = detect_project_in(&nested, &ProjectAliases::default());

    assert_eq!(at_root, "legal_contracts_api");
    assert_eq!(in_subdir, "legal_contracts_api");
}

#[test]
fn should_map_linked_worktree_to_main_repo_name() {
    let tmp = TempDir::new().unwrap();
    let repo = repo_with_commit(tmp.path(), "legal_contracts_api");
    let worktree = tmp.path().join(".wt-api-279");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/279",
            worktree.to_str().unwrap(),
        ],
    );
    let nested = worktree.join("src");
    std::fs::create_dir_all(&nested).unwrap();

    let at_root = detect_project_in(&worktree, &ProjectAliases::default());
    let in_subdir = detect_project_in(&nested, &ProjectAliases::default());

    assert_eq!(at_root, "legal_contracts_api");
    assert_eq!(in_subdir, "legal_contracts_api");
}

#[test]
fn should_prefer_alias_on_worktree_directory_over_main_repo_name() {
    let tmp = TempDir::new().unwrap();
    let repo = repo_with_commit(tmp.path(), "monorepo");
    let worktree = tmp.path().join(".wt-api-1");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wt",
            worktree.to_str().unwrap(),
        ],
    );

    let project = detect_project_in(&worktree, &aliases(&[(".wt-api-*", "api")]));

    assert_eq!(project, "api");
}

#[test]
fn should_apply_alias_to_resolved_main_repo_name() {
    let tmp = TempDir::new().unwrap();
    let repo = repo_with_commit(tmp.path(), "tlexplorerbff");

    let project = detect_project_in(&repo, &aliases(&[("tlexplorer*", "tlexplorer")]));

    assert_eq!(project, "tlexplorer");
}

#[test]
fn should_list_projects_with_observation_and_session_counts() {
    let db = Database::open_in_memory().unwrap();
    insert(&db, "alpha", "a1", "alpha one");
    insert(&db, "alpha", "a2", "alpha two");
    let gone = insert(&db, "alpha", "a3", "alpha three");
    db.soft_delete(gone).unwrap();
    db.create_session("alpha", "/a").unwrap();
    db.create_session("beta", "/b").unwrap();

    let projects = db.list_projects().unwrap();

    let summary: Vec<(String, i64, i64)> = projects
        .into_iter()
        .map(|p| (p.name, p.observations, p.sessions))
        .collect();
    assert_eq!(
        summary,
        vec![("alpha".to_string(), 2, 1), ("beta".to_string(), 0, 1)]
    );
}

#[test]
fn should_list_and_merge_project_that_only_has_prompts() {
    let db = Database::open_in_memory().unwrap();
    db.insert_prompt(None, "hi", Some("promptonly")).unwrap();

    let listed: Vec<String> = db
        .list_projects()
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    let outcome = db.merge_project("promptonly", "target").unwrap();

    assert_eq!(listed, vec!["promptonly".to_string()]);
    assert_eq!(outcome.prompts, 1);
    assert!(
        db.list_projects()
            .unwrap()
            .iter()
            .all(|p| p.name != "promptonly")
    );
}

#[test]
fn should_move_observations_sessions_and_prompts_when_merging_projects() {
    let db = Database::open_in_memory().unwrap();
    insert(&db, ".wt-api-279", "limiter", "zebra limiter notes");
    insert(&db, "legal_contracts_api", "existing", "existing notes");
    db.create_session(".wt-api-279", "/wt").unwrap();
    db.insert_prompt(
        None,
        "how does the walrus limiter work",
        Some(".wt-api-279"),
    )
    .unwrap();

    let outcome = db
        .merge_project(".wt-api-279", "legal_contracts_api")
        .unwrap();

    assert_eq!(outcome.observations, 1);
    assert_eq!(outcome.sessions, 1);
    assert_eq!(outcome.prompts, 1);
    let projects: Vec<String> = db
        .list_projects()
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(projects, vec!["legal_contracts_api".to_string()]);
    assert_eq!(
        db.search_fts("zebra", Some("legal_contracts_api"), 10)
            .unwrap()
            .len(),
        1
    );
    assert!(
        db.search_fts("zebra", Some(".wt-api-279"), 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        db.search_prompts("walrus", Some("legal_contracts_api"), 10)
            .unwrap()
            .len(),
        1
    );
}

fn keyed(project: &str, topic_key: &str, content: &str) -> NewObservation {
    NewObservation {
        project: project.into(),
        title: "journey".into(),
        content: content.into(),
        obs_type: "discovery".into(),
        concepts: None,
        facts: None,
        files: None,
        topic_key: Some(topic_key.into()),
        scope: "project".into(),
        session_id: None,
    }
}

fn active_ids_for_topic(db: &Database, project: &str, topic_key: &str) -> Vec<i64> {
    db.list_all_observations_for_export(Some(project), false)
        .unwrap()
        .into_iter()
        .filter(|o| o.topic_key.as_deref() == Some(topic_key))
        .map(|o| o.id)
        .collect()
}

#[test]
fn should_keep_single_active_row_when_merged_projects_share_topic_key() {
    let db = Database::open_in_memory().unwrap();
    let older = db
        .upsert_observation(&keyed(
            "legal_contracts_api",
            "legal-279/journey",
            "stale heron",
        ))
        .unwrap();
    db.sync_observation_to_fts(older).unwrap();
    let newer = db
        .upsert_observation(&keyed(".wt-api-279", "legal-279/journey", "fresh heron"))
        .unwrap();
    db.sync_observation_to_fts(newer).unwrap();

    let outcome = db
        .merge_project(".wt-api-279", "legal_contracts_api")
        .unwrap();

    assert_eq!(outcome.topic_key_conflicts, 1);
    assert_eq!(
        active_ids_for_topic(&db, "legal_contracts_api", "legal-279/journey"),
        vec![newer]
    );
    assert!(db.search_fts("stale", None, 10).unwrap().is_empty());
    let upserted = db
        .upsert_observation(&keyed(
            "legal_contracts_api",
            "legal-279/journey",
            "final heron",
        ))
        .unwrap();
    assert_eq!(upserted, newer);
    assert_eq!(
        active_ids_for_topic(&db, "legal_contracts_api", "legal-279/journey"),
        vec![newer]
    );
}

#[test]
fn should_not_report_conflicts_when_merged_topic_keys_differ() {
    let db = Database::open_in_memory().unwrap();
    db.upsert_observation(&keyed("main", "a/journey", "alpha"))
        .unwrap();
    db.upsert_observation(&keyed("wt", "b/journey", "beta"))
        .unwrap();

    let outcome = db.merge_project("wt", "main").unwrap();

    assert_eq!(outcome.topic_key_conflicts, 0);
    assert_eq!(active_ids_for_topic(&db, "main", "a/journey").len(), 1);
    assert_eq!(active_ids_for_topic(&db, "main", "b/journey").len(), 1);
}

#[test]
fn should_keep_soft_deleted_rows_out_of_fts_after_merge() {
    let db = Database::open_in_memory().unwrap();
    insert(&db, "old", "live", "live penguin");
    let gone = insert(&db, "old", "gone", "obsolete penguin");
    db.soft_delete(gone).unwrap();

    db.merge_project("old", "new").unwrap();

    assert!(db.search_fts("obsolete", None, 10).unwrap().is_empty());
    assert_eq!(db.search_fts("penguin", Some("new"), 10).unwrap().len(), 1);
}

#[test]
fn should_reject_merging_project_into_itself() {
    let db = Database::open_in_memory().unwrap();
    insert(&db, "same", "row", "content");

    let result = db.merge_project("same", "same");

    assert!(result.is_err());
}

#[test]
fn should_reject_merging_into_empty_project_name() {
    let db = Database::open_in_memory().unwrap();
    insert(&db, "from", "row", "content");

    let result = db.merge_project("from", "  ");

    assert!(result.is_err());
    assert_eq!(db.list_projects().unwrap()[0].name, "from");
}

#[test]
fn should_expand_filters_to_literal_and_canonical_names_without_duplicates() {
    let aliases = aliases(&[(".wt-api-*", "legal_contracts_api")]);
    let names = vec![
        ".wt-api-279".to_string(),
        "legal_contracts_api".to_string(),
        "cortexmem".to_string(),
    ];

    let expanded = aliases.expand_filters(&names, &[]);

    assert_eq!(
        expanded,
        vec![".wt-api-279", "legal_contracts_api", "cortexmem"]
    );
}

#[test]
fn should_expand_canonical_filter_to_stored_names_that_alias_to_it() {
    let aliases = aliases(&[(".wt-api-*", "legal_contracts_api")]);
    let stored = vec![
        ".wt-api-279".to_string(),
        ".wt-api-305".to_string(),
        "cortexmem".to_string(),
        "legal_contracts_api".to_string(),
    ];

    let expanded = aliases.expand_filters(&["legal_contracts_api".to_string()], &stored);

    assert_eq!(
        expanded,
        vec!["legal_contracts_api", ".wt-api-279", ".wt-api-305"]
    );
}

#[test]
fn session_start_should_resolve_worktree_directory_to_main_repo_name() {
    let tmp = TempDir::new().unwrap();
    let repo = repo_with_commit(tmp.path(), "legal_contracts_api");
    let worktree = tmp.path().join(".wt-api-279");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/279",
            worktree.to_str().unwrap(),
        ],
    );
    let server = CortexMemServer::new(Database::open_in_memory().unwrap(), None);

    let session_id = server
        .call_session_start(".wt-api-279", worktree.to_str().unwrap())
        .unwrap();

    let session = server.call_get_session(session_id).unwrap().unwrap();
    assert_eq!(session.project, "legal_contracts_api");
}

#[test]
fn session_start_should_keep_explicit_project_that_differs_from_directory_name() {
    let tmp = TempDir::new().unwrap();
    let repo = repo_with_commit(tmp.path(), "legal_contracts_api");
    let server = CortexMemServer::new(Database::open_in_memory().unwrap(), None);

    let session_id = server
        .call_session_start("chosen", repo.to_str().unwrap())
        .unwrap();

    let session = server.call_get_session(session_id).unwrap().unwrap();
    assert_eq!(session.project, "chosen");
}

#[test]
fn should_report_merge_counts_without_moving_rows_when_previewing() {
    let db = Database::open_in_memory().unwrap();
    insert(&db, "old", "first", "first content");
    insert(&db, "old", "second", "second content");

    let outcome = db.preview_project_merge("old", "new").unwrap();

    assert_eq!(outcome.observations, 2);
    let projects: Vec<String> = db
        .list_projects()
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(projects, vec!["old"]);
}

use cortexmem::db::{Database, NewObservation};
use cortexmem::memory::MemoryManager;
use cortexmem::memory::transfer::{ExportData, ExportOptions, parse_exclude_ids, parse_since_date};
use cortexmem::project::ProjectAliases;

fn manager() -> MemoryManager {
    MemoryManager::new(Database::open_in_memory().unwrap(), None)
}

struct Row<'a> {
    project: &'a str,
    title: &'a str,
    obs_type: &'a str,
    scope: &'a str,
    topic_key: Option<&'a str>,
    session_id: Option<i64>,
}

impl<'a> Row<'a> {
    fn new(project: &'a str, title: &'a str) -> Self {
        Self {
            project,
            title,
            obs_type: "discovery",
            scope: "project",
            topic_key: None,
            session_id: None,
        }
    }
}

fn insert(mgr: &MemoryManager, row: &Row<'_>) -> i64 {
    let id = mgr
        .db()
        .insert_observation(&NewObservation {
            project: row.project.into(),
            title: row.title.into(),
            content: format!("content of {}", row.title),
            obs_type: row.obs_type.into(),
            concepts: None,
            facts: None,
            files: None,
            topic_key: row.topic_key.map(String::from),
            scope: row.scope.into(),
            session_id: row.session_id,
        })
        .unwrap();
    mgr.db().sync_observation_to_fts(id).unwrap();
    id
}

fn export(mgr: &MemoryManager, options: ExportOptions) -> ExportData {
    mgr.export_data(&options).unwrap()
}

fn titles(data: &ExportData) -> Vec<&str> {
    data.observations.iter().map(|o| o.title.as_str()).collect()
}

#[test]
fn should_export_only_listed_projects_when_several_are_given() {
    let mgr = manager();
    insert(&mgr, &Row::new("alpha", "a"));
    insert(&mgr, &Row::new("beta", "b"));
    insert(&mgr, &Row::new("gamma", "g"));

    let data = export(
        &mgr,
        ExportOptions {
            projects: vec!["alpha".into(), "gamma".into()],
            ..ExportOptions::default()
        },
    );

    assert_eq!(titles(&data), vec!["a", "g"]);
    assert_eq!(data.project_filter.as_deref(), Some("alpha,gamma"));
}

#[test]
fn should_export_only_listed_types() {
    let mgr = manager();
    insert(
        &mgr,
        &Row {
            obs_type: "decision",
            ..Row::new("p", "d")
        },
    );
    insert(
        &mgr,
        &Row {
            obs_type: "bugfix",
            ..Row::new("p", "b")
        },
    );
    insert(&mgr, &Row::new("p", "x"));

    let data = export(
        &mgr,
        ExportOptions {
            types: vec!["decision".into(), "bugfix".into()],
            ..ExportOptions::default()
        },
    );

    assert_eq!(titles(&data), vec!["d", "b"]);
}

#[test]
fn should_omit_excluded_ids_from_export() {
    let mgr = manager();
    let first = insert(&mgr, &Row::new("p", "first"));
    insert(&mgr, &Row::new("p", "second"));
    let third = insert(&mgr, &Row::new("p", "third"));

    let data = export(
        &mgr,
        ExportOptions {
            exclude_ids: vec![first, third],
            ..ExportOptions::default()
        },
    );

    assert_eq!(titles(&data), vec!["second"]);
}

#[test]
fn should_export_only_rows_after_since_id() {
    let mgr = manager();
    let first = insert(&mgr, &Row::new("p", "old"));
    insert(&mgr, &Row::new("p", "new"));

    let data = export(
        &mgr,
        ExportOptions {
            since_id: Some(first),
            ..ExportOptions::default()
        },
    );

    assert_eq!(titles(&data), vec!["new"]);
}

#[test]
fn should_export_only_rows_updated_since_date() {
    let mgr = manager();
    let old = insert(&mgr, &Row::new("p", "old"));
    insert(&mgr, &Row::new("p", "fresh"));
    mgr.db().backdate_observation(old, 30).unwrap();
    let since = (chrono::Utc::now() - chrono::Duration::days(7))
        .format("%Y-%m-%d")
        .to_string();

    let data = export(
        &mgr,
        ExportOptions {
            since: Some(since),
            ..ExportOptions::default()
        },
    );

    assert_eq!(titles(&data), vec!["fresh"]);
}

#[test]
fn should_reject_unparseable_since_date() {
    let mgr = manager();
    insert(&mgr, &Row::new("p", "row"));

    let result = mgr.export_data(&ExportOptions {
        since: Some("last tuesday".into()),
        ..ExportOptions::default()
    });

    let err = result.unwrap_err().to_string();
    assert!(err.contains("last tuesday"), "{err}");
}

#[test]
fn should_export_only_rows_with_matching_scope() {
    let mgr = manager();
    insert(&mgr, &Row::new("p", "shared"));
    insert(
        &mgr,
        &Row {
            scope: "personal",
            ..Row::new("p", "mine")
        },
    );

    let data = export(
        &mgr,
        ExportOptions {
            scope: Some("personal".into()),
            ..ExportOptions::default()
        },
    );

    assert_eq!(titles(&data), vec!["mine"]);
}

#[test]
fn should_export_only_global_rows_when_cli_scope_is_global() {
    let mgr = manager();
    insert(&mgr, &Row::new("p", "shared"));
    insert(
        &mgr,
        &Row {
            scope: "global",
            ..Row::new("p", "cross-project")
        },
    );
    let scope = cortexmem::cli::export::parse_export_scope("global").unwrap();

    let data = export(
        &mgr,
        ExportOptions {
            scope: Some(scope),
            ..ExportOptions::default()
        },
    );

    assert_eq!(titles(&data), vec!["cross-project"]);
}

#[test]
fn should_export_only_rows_whose_topic_key_starts_with_prefix() {
    let mgr = manager();
    insert(
        &mgr,
        &Row {
            topic_key: Some("legal/305/spec"),
            ..Row::new("p", "spec")
        },
    );
    insert(
        &mgr,
        &Row {
            topic_key: Some("legal_305/other"),
            ..Row::new("p", "lookalike")
        },
    );
    insert(&mgr, &Row::new("p", "untopiced"));

    let data = export(
        &mgr,
        ExportOptions {
            topic_prefix: Some("legal/305".into()),
            ..ExportOptions::default()
        },
    );

    assert_eq!(titles(&data), vec!["spec"]);
}

#[test]
fn should_treat_like_wildcards_in_topic_prefix_literally() {
    let mgr = manager();
    insert(
        &mgr,
        &Row {
            topic_key: Some("legalX305"),
            ..Row::new("p", "wildcard victim")
        },
    );

    let data = export(
        &mgr,
        ExportOptions {
            topic_prefix: Some("legal_305".into()),
            ..ExportOptions::default()
        },
    );

    assert!(data.observations.is_empty());
}

#[test]
fn should_apply_all_filters_together() {
    let mgr = manager();
    let skipped = insert(
        &mgr,
        &Row {
            obs_type: "decision",
            ..Row::new("alpha", "before cursor")
        },
    );
    insert(
        &mgr,
        &Row {
            obs_type: "decision",
            ..Row::new("alpha", "wanted")
        },
    );
    let excluded = insert(
        &mgr,
        &Row {
            obs_type: "decision",
            ..Row::new("alpha", "excluded")
        },
    );
    insert(
        &mgr,
        &Row {
            obs_type: "bugfix",
            ..Row::new("alpha", "wrong type")
        },
    );
    insert(
        &mgr,
        &Row {
            obs_type: "decision",
            ..Row::new("beta", "wrong project")
        },
    );

    let data = export(
        &mgr,
        ExportOptions {
            projects: vec!["alpha".into()],
            types: vec!["decision".into()],
            exclude_ids: vec![excluded],
            since_id: Some(skipped),
            ..ExportOptions::default()
        },
    );

    assert_eq!(titles(&data), vec!["wanted"]);
}

#[test]
fn should_write_highest_exported_id_as_max_id_cursor() {
    let mgr = manager();
    insert(&mgr, &Row::new("p", "a"));
    let last = insert(&mgr, &Row::new("p", "b"));

    let data = export(&mgr, ExportOptions::default());

    assert_eq!(data.max_id, Some(last));
    let json = serde_json::to_value(&data).unwrap();
    assert_eq!(json["max_id"], serde_json::json!(last));
}

#[test]
fn should_keep_since_id_as_cursor_when_nothing_new_was_exported() {
    let mgr = manager();
    let only = insert(&mgr, &Row::new("p", "a"));

    let data = export(
        &mgr,
        ExportOptions {
            since_id: Some(only),
            ..ExportOptions::default()
        },
    );

    assert!(data.observations.is_empty());
    assert_eq!(data.max_id, Some(only));
}

#[test]
fn should_export_only_new_rows_when_continuing_from_previous_cursor() {
    let mgr = manager();
    insert(&mgr, &Row::new("p", "first batch"));
    let first = export(&mgr, ExportOptions::default());
    insert(&mgr, &Row::new("p", "second batch"));

    let second = export(
        &mgr,
        ExportOptions {
            since_id: first.max_id,
            ..ExportOptions::default()
        },
    );

    assert_eq!(titles(&second), vec!["second batch"]);
}

#[test]
fn should_export_only_sessions_referenced_by_rows_when_rows_are_narrowed() {
    let mgr = manager();
    let used = mgr.db().create_session("p", "/used").unwrap();
    mgr.db().create_session("p", "/unused").unwrap();
    insert(
        &mgr,
        &Row {
            obs_type: "decision",
            session_id: Some(used),
            ..Row::new("p", "kept")
        },
    );

    let data = export(
        &mgr,
        ExportOptions {
            types: vec!["decision".into()],
            ..ExportOptions::default()
        },
    );

    let sessions: Vec<i64> = data.sessions.iter().map(|s| s.id).collect();
    assert_eq!(sessions, vec![used]);
}

#[test]
fn should_export_sessions_of_listed_projects_only() {
    let mgr = manager();
    let alpha = mgr.db().create_session("alpha", "/a").unwrap();
    mgr.db().create_session("beta", "/b").unwrap();
    let gamma = mgr.db().create_session("gamma", "/g").unwrap();

    let data = export(
        &mgr,
        ExportOptions {
            projects: vec!["alpha".into(), "gamma".into()],
            ..ExportOptions::default()
        },
    );

    let sessions: Vec<i64> = data.sessions.iter().map(|s| s.id).collect();
    assert_eq!(sessions, vec![alpha, gamma]);
}

#[test]
fn should_parse_exclude_ids_separated_by_commas_whitespace_and_lines() {
    let text = "# reviewed leaks\n148, 150\n 151\t152\n\n";

    let ids = parse_exclude_ids(text).unwrap();

    assert_eq!(ids, vec![148, 150, 151, 152]);
}

#[test]
fn should_reject_exclude_ids_with_non_numeric_token() {
    let result = parse_exclude_ids("148\nabc");

    let err = result.unwrap_err().to_string();
    assert!(err.contains("abc"), "{err}");
}

#[test]
fn should_normalize_since_date_formats_to_stored_timestamp_format() {
    let date_only = parse_since_date("2026-12-01").unwrap();
    let timestamp = parse_since_date("2026-12-01 08:30:00").unwrap();
    let rfc3339 = parse_since_date("2026-12-01T08:30:00-03:00").unwrap();

    assert_eq!(date_only, "2026-12-01 00:00:00");
    assert_eq!(timestamp, "2026-12-01 08:30:00");
    assert_eq!(rfc3339, "2026-12-01 11:30:00");
}

#[test]
fn should_export_legacy_alias_rows_and_canonical_rows_when_filtering_by_alias_name() {
    let mgr = manager();
    insert(&mgr, &Row::new(".wt-api-279", "legacy"));
    insert(&mgr, &Row::new("legal_contracts_api", "canonical"));
    insert(&mgr, &Row::new("other", "unrelated"));
    let map = [(".wt-api-*".to_string(), "legal_contracts_api".to_string())]
        .into_iter()
        .collect();
    let aliases = ProjectAliases::new(&map);

    let data = export(
        &mgr,
        ExportOptions {
            projects: aliases.expand_filters(&[".wt-api-279".to_string()], &[]),
            ..ExportOptions::default()
        },
    );

    assert_eq!(titles(&data), vec!["legacy", "canonical"]);
}

fn stored_project_names(mgr: &MemoryManager) -> Vec<String> {
    mgr.db()
        .list_projects()
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect()
}

#[test]
fn should_export_legacy_alias_rows_when_filtering_by_canonical_name() {
    let mgr = manager();
    insert(&mgr, &Row::new(".wt-api-279", "legacy"));
    insert(&mgr, &Row::new("legal_contracts_api", "canonical"));
    insert(&mgr, &Row::new("other", "unrelated"));
    let map = [(".wt-api-*".to_string(), "legal_contracts_api".to_string())]
        .into_iter()
        .collect();
    let aliases = ProjectAliases::new(&map);
    let stored = stored_project_names(&mgr);

    let data = export(
        &mgr,
        ExportOptions {
            projects: aliases.expand_filters(&["legal_contracts_api".to_string()], &stored),
            ..ExportOptions::default()
        },
    );

    assert_eq!(titles(&data), vec!["legacy", "canonical"]);
}

#[test]
fn should_keep_excluded_highest_id_out_when_continuing_from_cursor() {
    let mgr = manager();
    insert(&mgr, &Row::new("p", "a"));
    let secret = insert(&mgr, &Row::new("p", "secret"));
    let first = export(
        &mgr,
        ExportOptions {
            exclude_ids: vec![secret],
            ..ExportOptions::default()
        },
    );

    let next = export(
        &mgr,
        ExportOptions {
            since_id: first.max_id,
            ..ExportOptions::default()
        },
    );

    assert_eq!(first.max_id, Some(secret));
    assert!(titles(&next).is_empty());
}

#[test]
fn should_advance_cursor_past_rows_skipped_by_type_filter() {
    let mgr = manager();
    insert(&mgr, &Row::new("p", "wanted"));
    let skipped = insert(
        &mgr,
        &Row {
            obs_type: "bugfix",
            ..Row::new("p", "skipped")
        },
    );

    let data = export(
        &mgr,
        ExportOptions {
            types: vec!["discovery".into()],
            ..ExportOptions::default()
        },
    );

    assert_eq!(data.max_id, Some(skipped));
}

#[test]
fn should_mark_filtered_export_as_partial_and_record_filters() {
    let mgr = manager();
    let a = insert(&mgr, &Row::new("p", "a"));
    insert(&mgr, &Row::new("p", "b"));

    let data = export(
        &mgr,
        ExportOptions {
            exclude_ids: vec![a],
            types: vec!["discovery".into()],
            ..ExportOptions::default()
        },
    );

    assert!(data.is_partial());
    let json = serde_json::to_value(&data).unwrap();
    assert_eq!(json["partial"], serde_json::json!(true));
    assert_eq!(json["filters"]["exclude_ids"], serde_json::json!([a]));
    assert_eq!(json["filters"]["types"], serde_json::json!(["discovery"]));
}

#[test]
fn should_not_mark_unfiltered_export_as_partial() {
    let mgr = manager();
    insert(&mgr, &Row::new("p", "a"));

    let data = export(&mgr, ExportOptions::default());

    assert!(!data.is_partial());
    let json = serde_json::to_value(&data).unwrap();
    assert!(json.get("partial").is_none());
    assert!(json.get("filters").is_none());
}

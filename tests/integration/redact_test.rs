use cortexmem::config::RedactionConfig;
use cortexmem::db::Database;
use cortexmem::mcp::{CortexMemServer, protocol};
use cortexmem::memory::detect::Detector;
use cortexmem::memory::redact::Redactor;

const FAKE_CLONE_URL: &str = concat!(
    "https://oauth2:glpat-",
    "FAKEfakeFAKEfake1234@gitlab.example.test/app"
);
const FAKE_TOKEN_BODY: &str = "FAKEfakeFAKEfake1234";
const REDACTED_CLONE_URL: &str = "https://oauth2:[REDACTED:gitlab_token]@gitlab.example.test/app";
const FAKE_AWS_KEY: &str = concat!("AKIA", "FAKEFAKEFAKE2345");

fn test_server() -> CortexMemServer {
    CortexMemServer::new(Database::open_in_memory().unwrap(), None)
}

fn save(server: &CortexMemServer, title: &str, content: &str) -> cortexmem::memory::SaveResult {
    server
        .call_save(
            "proj", title, content, "config", None, None, None, None, None,
        )
        .unwrap()
}

#[test]
fn should_store_redacted_content_when_saving_a_clone_url_with_a_token() {
    let server = test_server();

    let result = save(
        &server,
        "DB config",
        &format!("connect with {FAKE_CLONE_URL}"),
    );

    let obs = server.call_get(result.id).unwrap().unwrap();
    assert_eq!(obs.content, format!("connect with {REDACTED_CLONE_URL}"));
    assert_eq!(result.redacted, 1);
}

#[test]
fn should_not_index_secret_in_fts_when_saving() {
    let server = test_server();

    save(
        &server,
        "DB config",
        &format!("connect with {FAKE_CLONE_URL}"),
    );

    let mgr = server.memory_lock();
    let hits = mgr.db().search_fts(FAKE_TOKEN_BODY, None, 10).unwrap();
    assert!(hits.is_empty());
    let redacted_hits = mgr.db().search_fts("REDACTED", None, 10).unwrap();
    assert_eq!(redacted_hits.len(), 1);
}

#[test]
fn should_redact_title_facts_and_concepts() {
    let server = test_server();

    let result = server
        .call_save(
            "proj",
            &format!("key {FAKE_AWS_KEY}"),
            "plain content",
            "config",
            Some(vec![format!("aws {FAKE_AWS_KEY}")]),
            Some(vec![concat!("token glpat-", "FAKEfakeFAKEfake1234").into()]),
            None,
            None,
            None,
        )
        .unwrap();

    let obs = server.call_get(result.id).unwrap().unwrap();
    assert_eq!(obs.title, "key [REDACTED:aws_access_key]");
    assert_eq!(
        obs.concepts,
        Some(vec!["aws [REDACTED:aws_access_key]".to_string()])
    );
    assert_eq!(
        obs.facts,
        Some(vec!["token [REDACTED:gitlab_token]".to_string()])
    );
    assert_eq!(result.redacted, 3);
}

#[test]
fn should_not_leak_secret_into_autotagged_concepts() {
    let server = test_server();

    let result = save(
        &server,
        "Token setup",
        concat!("GITLAB_TOKEN=glpat-", "FAKEfakeFAKEfake1234"),
    );

    let obs = server.call_get(result.id).unwrap().unwrap();
    let concepts = obs.concepts.unwrap_or_default().join(" ");
    assert!(!concepts.contains("glpat"), "concepts leaked: {concepts}");
    assert!(!concepts.to_lowercase().contains("fakefake"));
}

#[test]
fn should_redact_on_topic_key_upsert() {
    let server = test_server();
    server
        .call_save(
            "proj",
            "DB",
            "first version",
            "config",
            None,
            None,
            None,
            Some("config/db".into()),
            None,
        )
        .unwrap();

    let result = server
        .call_save(
            "proj",
            "DB",
            concat!("key AKIA", "FAKEFAKEFAKE2345 now"),
            "config",
            None,
            None,
            None,
            Some("config/db".into()),
            None,
        )
        .unwrap();

    let obs = server.call_get(result.id).unwrap().unwrap();
    assert_eq!(obs.content, "key [REDACTED:aws_access_key] now");
    assert_eq!(result.redacted, 1);
}

#[test]
fn should_redact_sync_mutation_payload() {
    let server = test_server();

    save(
        &server,
        "DB config",
        &format!("connect with {FAKE_CLONE_URL}"),
    );

    let mgr = server.memory_lock();
    let mutations = mgr.db().list_unacked_mutations(10).unwrap();
    assert_eq!(mutations.len(), 1);
    assert!(!mutations[0].payload.contains(FAKE_TOKEN_BODY));
}

#[test]
fn should_report_redacted_count_in_mem_save_output() {
    let server = test_server();
    let result = save(
        &server,
        "DB config",
        &format!("connect with {FAKE_CLONE_URL}"),
    );

    let output = protocol::format_save_result(&result);

    assert!(output.contains("redacted=1"), "output was {output}");
}

#[test]
fn should_redact_prompt_content_and_report_count() {
    let server = test_server();

    let saved = server
        .call_save_prompt(
            None,
            concat!("deploy with glpat-", "FAKEfakeFAKEfake1234"),
            Some("proj"),
        )
        .unwrap();

    let prompts = server.call_recent_prompts(Some("proj"), 10).unwrap();
    assert_eq!(prompts[0].content, "deploy with [REDACTED:gitlab_token]");
    assert_eq!(saved.redacted, 1);
    assert!(saved.id > 0);
}

#[test]
fn should_redact_search_feedback_query() {
    let server = test_server();
    let result = save(&server, "note", "plain");

    {
        let mgr = server.memory_lock();
        mgr.record_search_feedback(
            concat!("why does sk-ant-", "FAKEfakeFAKEfake1234 fail"),
            result.id,
            None,
        )
        .unwrap();
    }

    let mgr = server.memory_lock();
    let rows = mgr.db().list_feedback_for_scrub(None).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text, "why does [REDACTED:anthropic_key] fail");
}

#[test]
fn should_store_verbatim_when_redaction_disabled() {
    let server = test_server().with_redactor(Redactor::disabled());

    let result = save(&server, "DB config", "password=hunter2");

    let obs = server.call_get(result.id).unwrap().unwrap();
    assert_eq!(obs.content, "password=hunter2");
    assert_eq!(result.redacted, 0);
}

#[test]
fn should_apply_extra_patterns_when_configured() {
    let config = RedactionConfig {
        enabled: true,
        extra_patterns: vec![r"EMP-[0-9]{5}".into()],
    };
    let server = test_server().with_redactor(Redactor::from_config(&config));

    let result = save(&server, "HR", "employee EMP-12345 onboarded");

    let obs = server.call_get(result.id).unwrap().unwrap();
    assert_eq!(obs.content, "employee [REDACTED:custom] onboarded");
}

#[test]
fn should_keep_hashes_and_uuids_intact_when_saving() {
    let server = test_server();
    let content =
        "commit a9d5873f0c1e2b3d4c5e6f708192a3b4c5d6e7f8 id 550e8400-e29b-41d4-a716-446655440000";

    let result = save(&server, "Refs", content);

    let obs = server.call_get(result.id).unwrap().unwrap();
    assert_eq!(obs.content, content);
    assert_eq!(result.redacted, 0);
}

#[test]
fn should_redact_content_on_update_and_report_count() {
    let server = test_server();
    let saved = save(&server, "DB", "plain");

    let redacted = server
        .call_update(saved.id, None, Some(FAKE_CLONE_URL), None, None, None)
        .unwrap();

    let obs = server.call_get(saved.id).unwrap().unwrap();
    assert_eq!(obs.content, REDACTED_CLONE_URL);
    assert_eq!(redacted, 1);
    let mgr = server.memory_lock();
    assert!(
        mgr.db()
            .search_fts(FAKE_TOKEN_BODY, None, 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn should_drop_previous_content_from_fts_on_topic_key_upsert() {
    let server = test_server();
    let topic = Some("config/db".to_string());
    server
        .call_save(
            "proj",
            "DB",
            "legacyterm notes",
            "config",
            None,
            None,
            None,
            topic.clone(),
            None,
        )
        .unwrap();

    server
        .call_save(
            "proj",
            "DB",
            "fresh notes",
            "config",
            None,
            None,
            None,
            topic,
            None,
        )
        .unwrap();

    let mgr = server.memory_lock();
    assert!(
        mgr.db()
            .search_fts("legacyterm", None, 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(mgr.db().search_fts("fresh", None, 10).unwrap().len(), 1);
}

#[test]
fn should_redact_session_summary() {
    let server = test_server();
    let session = server.call_session_start("proj", "/tmp").unwrap();

    server
        .call_session_summary(session, concat!("rotated AKIA", "FAKEFAKEFAKE2345"))
        .unwrap();

    let row = server.call_get_session(session).unwrap().unwrap();
    assert_eq!(
        row.summary.as_deref(),
        Some("rotated [REDACTED:aws_access_key]")
    );
}

#[test]
fn should_keep_code_that_only_references_a_secret_intact() {
    let cases = [
        "const token = await fetchToken(user);",
        r#"password = os.environ["DB_PASS"]"#,
        "secret = process.env.SECRET",
        "apiKey = this.config.apiKey",
        "let password = read_password()?;",
        "export GITHUB_TOKEN=$(gh auth token)",
        "token = new TokenProvider(config)",
        "let token = std::env::var(\"API_TOKEN\")?;",
        "token = getToken(user)",
        "sort_key=created_at",
        "Basic authentication is disabled",
        "docker run -p8080:80 image",
        "gcc -pthread main.c",
    ];

    assert_untouched_by_both_tiers(&cases);
}

fn assert_untouched_by_both_tiers(cases: &[&str]) {
    let redactor = Redactor::default();
    let detector = Detector::default();

    for input in cases {
        let saved = redactor.redact(input);
        let flagged = detector.redact(input);

        assert_eq!(saved.text, *input, "tier 1 changed {input:?}");
        assert_eq!(flagged.count, 0, "gate flagged {input:?}: {}", flagged.text);
    }
}

#[test]
fn should_flag_common_credential_shapes_at_the_gate() {
    let stripe = concat!("sk_", "live_", "FAKEfakeFAKEfake1234");
    let google = concat!("AIza", "FAKEfakeFAKEfakeFAKEfakeFAKEfake123");
    let npm = concat!("npm_", "FAKEfakeFAKEfakeFAKEfakeFAKEfake1234");
    let hugging = concat!("hf_", "FAKEfakeFAKEfakeFAKEfakeFAKEfake12");
    let cases = [
        "Authorization: Basic dXNlcjpGYWtlUGFzc3cwcmQ=".to_string(),
        format!("stripe key {stripe}"),
        format!("maps key {google}"),
        format!("registry token {npm}"),
        format!("hub token {hugging}"),
        "ENCRYPTION_KEY=FAKEfake1234FAKEfake".to_string(),
        "credentials: FakeCred1234".to_string(),
        "mysql -u root -pFakePassw0rd".to_string(),
    ];
    let leaked = [
        "dXNlcjpGYWtlUGFzc3cwcmQ",
        stripe,
        google,
        npm,
        hugging,
        "FAKEfake1234FAKEfake",
        "FakeCred1234",
        "FakePassw0rd",
    ];
    let detector = Detector::default();

    for input in &cases {
        let r = detector.redact(input);

        assert!(
            r.count >= 1,
            "expected redaction for {input:?}, got {}",
            r.text
        );
        for secret in leaked {
            assert!(!r.text.contains(secret), "{secret} leaked in {}", r.text);
        }
    }
}

#[test]
fn should_keep_non_secret_settings_reported_as_false_positives() {
    let cases = [
        "sort_key=createdAt",
        "partition_key: tenantId",
        "idempotency_key=Order123",
        "public_key=MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE",
        "token_endpoint: https://kc.example.test/realms/fake/protocol/openid-connect/token",
        "password_policy=MinLength12",
        "auth_mode=Keycloak2FA",
        "SECRET_ARN=arn:aws:secretsmanager:us-east-1:123456789012:secret:fake-db-AbCdEf",
        "token: ReturnType<typeof useAuth>",
    ];

    assert_untouched_by_both_tiers(&cases);
}

#[test]
fn should_flag_credential_formats_missed_before() {
    let telegram = concat!("123456789:AA", "FAKEfakeFAKEfakeFAKEfakeFAKEfake1");
    let cases = [
        ("docker login -u admin -p FakePass123", "FakePass123"),
        ("mysql -u root -p FakePass123", "FakePass123"),
        (
            "aws configure set aws_secret_access_key FakeAwsSecretKeyValue00",
            "FakeAwsSecretKeyValue00",
        ),
        ("password: |\n    FakePass123", "FakePass123"),
        ("- name: DB_PASSWORD\n  value: FakePass123", "FakePass123"),
        ("Pa55word=FakePass123", "FakePass123"),
        ("the password is `FakePass123`", "FakePass123"),
        (telegram, "FAKEfakeFAKEfakeFAKEfakeFAKEfake1"),
        (
            concat!("wJalrXUtnFEMI/K7MDEN", "G/bPxRfiCYFAKEKEY000"),
            concat!("wJalrXUtnFEMI/K7MDEN", "G/bPxRfiCYFAKEKEY000"),
        ),
    ];
    let detector = Detector::default();

    for (input, secret) in cases {
        let r = detector.redact(input);

        assert!(r.count >= 1, "expected redaction for {input:?}");
        assert!(!r.text.contains(secret), "{secret} leaked in {}", r.text);
    }
}

#[test]
fn should_save_this_repos_ci_workflows_without_redacting_anything() {
    let workflows = [
        include_str!("../../.github/workflows/release.yml"),
        include_str!("../../.github/workflows/build-release.yml"),
        include_str!("../../.github/workflows/ci.yml"),
        include_str!("../../.github/workflows/release-dry-run.yml"),
    ];

    for workflow in workflows {
        let r = Redactor::default().redact(workflow);

        assert_eq!(r.count, 0, "unexpected redactions: {:?}", r.findings);
    }
}

fn assert_value_fully_redacted(input: &str, fragments: &[&str]) {
    let redaction = Detector::default().redact(input);

    assert!(redaction.count > 0, "not redacted: {input}");
    let leaked: Vec<&&str> = fragments
        .iter()
        .filter(|f| redaction.text.contains(**f))
        .collect();
    assert!(
        leaked.is_empty(),
        "{input} -> {} leaks {leaked:?}",
        redaction.text
    );
}

#[test]
fn should_redact_whole_bare_value_containing_an_ampersand() {
    assert_value_fully_redacted("DB_PASSWORD=Fake&Pass123xyz", &["Fake", "&Pass123xyz"]);
}

#[test]
fn should_redact_whole_bare_value_with_ampersand_before_a_comment() {
    assert_value_fully_redacted("DB_PASSWORD=Fake&Pass123 # generated", &["&Pass123"]);
}

#[test]
fn should_redact_short_head_followed_by_symbols() {
    assert_value_fully_redacted("PASSWORD=Fa&ke=Tail123", &["Tail123", "Fa&ke"]);
}

#[test]
fn should_redact_double_quoted_value_containing_an_escaped_quote() {
    assert_value_fully_redacted(
        r#"{"password":"Fa\"keSecretTail123"}"#,
        &["keSecretTail123"],
    );
}

#[test]
fn should_redact_single_quoted_value_containing_an_escaped_quote() {
    assert_value_fully_redacted(r"password = 'Fake\'Pass123'", &["Pass123"]);
}

#[test]
fn should_keep_url_query_parameters_after_a_redacted_token() {
    let redaction =
        Detector::default().redact("https://api.example.test/v1?token=FakeTok3n99&page=2");

    assert!(!redaction.text.contains("FakeTok3n99"));
    assert!(redaction.text.ends_with("&page=2"));
}

#[test]
fn should_keep_escaped_json_key_form_working() {
    let redaction = Detector::default().redact(r#"{\"password\":\"FakePass123\"}"#);

    assert!(!redaction.text.contains("FakePass123"));
    assert!(redaction.text.ends_with(r#"\"}"#));
}

#[test]
fn should_keep_url_without_credentials_assigned_to_a_secret_key() {
    let input = "API_TOKEN=https://api.example.test/v1/tokens";

    let redaction = Detector::default().redact(input);

    assert_eq!(redaction.text, input);
}

#[test]
fn should_still_redact_password_inside_url_assigned_to_a_secret_key() {
    let redaction =
        Detector::default().redact("API_TOKEN=https://u:FakePassw0rd@api.example.test/v1");

    assert!(!redaction.text.contains("FakePassw0rd"));
}

#[test]
fn should_keep_next_form_parameter_after_a_redacted_value() {
    let redaction = Detector::default().redact("token=FakeTok3n99&page=2");

    assert!(!redaction.text.contains("FakeTok3n99"));
    assert!(redaction.text.ends_with("&page=2"));
}

#[test]
fn should_still_redact_camel_case_value_ending_in_digits() {
    let redaction = Detector::default().redact("password: FakePassword123");

    assert!(!redaction.text.contains("FakePassword123"));
}

#[test]
fn should_still_redact_standalone_passphrase_line() {
    let redaction = Detector::default().redact("password: correct horse battery staple");

    assert!(!redaction.text.contains("horse battery staple"));
}

use std::io::Write;

use cortexmem::cli::doctor::{CheckStatus, check_config, run_checks};
use cortexmem::db::Database;
use cortexmem::mcp::CortexMemServer;

#[test]
fn doctor_should_return_check_results() {
    let db = Database::open_in_memory().unwrap();
    let server = CortexMemServer::new(db, None);
    let results = run_checks(&server);

    assert!(!results.is_empty());
    assert!(
        results
            .iter()
            .any(|r| r.name == "Binary version" && r.passed())
    );
    assert!(results.iter().any(|r| r.name == "Database" && r.passed()));
    assert!(
        results
            .iter()
            .any(|r| r.name == "Schema version" && r.passed())
    );
}

#[test]
fn doctor_should_check_fts_and_vector_indices() {
    let db = Database::open_in_memory().unwrap();
    let server = CortexMemServer::new(db, None);
    let results = run_checks(&server);

    let fts = results.iter().find(|r| r.name == "FTS5 index").unwrap();
    assert_eq!(fts.status, CheckStatus::Ok);
    assert!(fts.detail.contains("0 entries"));

    let vec = results.iter().find(|r| r.name == "Vector index").unwrap();
    assert_eq!(vec.status, CheckStatus::Ok);
    assert!(vec.detail.contains("0 entries"));
}

#[test]
fn doctor_should_warn_for_missing_embedding_model() {
    let db = Database::open_in_memory().unwrap();
    let server = CortexMemServer::new(db, None);
    let results = run_checks(&server);

    let model = results
        .iter()
        .find(|r| r.name == "Embedding model")
        .unwrap();
    assert_eq!(model.status, CheckStatus::Warn);
}

#[test]
fn doctor_should_have_eleven_checks() {
    let db = Database::open_in_memory().unwrap();
    let server = CortexMemServer::new(db, None);
    let results = run_checks(&server);
    assert_eq!(results.len(), 11);
}

#[test]
fn doctor_should_fail_config_check_with_the_invalid_pattern() {
    let mut f = tempfile::NamedTempFile::new().unwrap();
    writeln!(f, "[redaction]").unwrap();
    writeln!(f, "extra_patterns = [\"FAKE-(unclosed\"]").unwrap();
    let loaded = cortexmem::config::Config::try_load_from_path(Some(f.path()));

    let result = check_config(&loaded);

    assert_eq!(result.status, CheckStatus::Fail);
    assert!(
        result.detail.contains("FAKE-(unclosed"),
        "{}",
        result.detail
    );
}

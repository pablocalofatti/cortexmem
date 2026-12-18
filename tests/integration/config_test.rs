use std::io::Write;
use tempfile::NamedTempFile;

#[test]
fn should_parse_default_config_when_no_file_exists() {
    let config = cortexmem::config::Config::load_from_path(None);
    assert_eq!(config.embedding.model, "AllMiniLML6V2");
}

#[test]
fn should_parse_config_from_toml_file() {
    let mut f = NamedTempFile::new().unwrap();
    writeln!(f, "[embedding]").unwrap();
    writeln!(f, "model = \"BGESmallENV15\"").unwrap();
    let config = cortexmem::config::Config::load_from_path(Some(f.path()));
    assert_eq!(config.embedding.model, "BGESmallENV15");
}

#[test]
fn should_store_and_read_embedding_model_in_meta() {
    let db = cortexmem::db::Database::open_in_memory().unwrap();
    db.set_meta("embedding_model", "BGESmallENV15").unwrap();
    assert_eq!(
        db.get_meta("embedding_model"),
        Some("BGESmallENV15".to_string())
    );
}

#[test]
fn should_enable_redaction_by_default_when_no_file_exists() {
    let config = cortexmem::config::Config::load_from_path(None);

    assert!(config.redaction.enabled);
    assert!(config.redaction.extra_patterns.is_empty());
}

#[test]
fn should_parse_redaction_section_from_toml_file() {
    let mut f = NamedTempFile::new().unwrap();
    writeln!(f, "[redaction]").unwrap();
    writeln!(f, "enabled = false").unwrap();
    writeln!(f, "extra_patterns = [\"EMP-[0-9]{{5}}\"]").unwrap();

    let config = cortexmem::config::Config::load_from_path(Some(f.path()));

    assert!(!config.redaction.enabled);
    assert_eq!(config.redaction.extra_patterns, vec!["EMP-[0-9]{5}"]);
}

#[test]
fn should_keep_redaction_settings_when_model_name_is_unknown() {
    let mut f = NamedTempFile::new().unwrap();
    writeln!(f, "[embedding]").unwrap();
    writeln!(f, "model = \"NoSuchModel\"").unwrap();
    writeln!(f, "[redaction]").unwrap();
    writeln!(f, "extra_patterns = [\"EMP-[0-9]{{5}}\"]").unwrap();

    let config = cortexmem::config::Config::load_from_path(Some(f.path()));

    assert_eq!(config.embedding.model, "AllMiniLML6V2");
    assert_eq!(config.redaction.extra_patterns.len(), 1);
}

#[test]
fn should_use_default_for_unknown_keys() {
    let mut f = NamedTempFile::new().unwrap();
    writeln!(f, "[some_future_section]").unwrap();
    writeln!(f, "key = \"value\"").unwrap();
    let config = cortexmem::config::Config::load_from_path(Some(f.path()));
    assert_eq!(config.embedding.model, "AllMiniLML6V2");
}

#[test]
fn should_default_to_empty_http_cors_allowlist() {
    let config = cortexmem::config::Config::load_from_path(None);

    assert!(config.http.cors_origins.is_empty());
}

#[test]
fn should_parse_http_cors_origins_from_toml_file() {
    let mut f = NamedTempFile::new().unwrap();
    writeln!(f, "[http]").unwrap();
    writeln!(f, "cors_origins = [\"http://localhost:5173\"]").unwrap();

    let config = cortexmem::config::Config::load_from_path(Some(f.path()));

    assert_eq!(config.http.cors_origins, vec!["http://localhost:5173"]);
}

#[test]
fn should_reject_invalid_extra_pattern_when_loading_strictly() {
    let mut f = NamedTempFile::new().unwrap();
    writeln!(f, "[redaction]").unwrap();
    writeln!(
        f,
        "extra_patterns = [\"FAKE-[0-9]{{4}}\", \"FAKE-(unclosed\"]"
    )
    .unwrap();

    let err = cortexmem::config::Config::try_load_from_path(Some(f.path())).unwrap_err();

    let message = format!("{err:#}");
    assert!(message.contains("FAKE-(unclosed"), "{message}");
    assert!(!message.contains("FAKE-[0-9]{4}"), "{message}");
}

#[test]
fn should_reject_unparsable_config_when_loading_strictly() {
    let mut f = NamedTempFile::new().unwrap();
    writeln!(f, "[redaction").unwrap();

    let err = cortexmem::config::Config::try_load_from_path(Some(f.path())).unwrap_err();

    assert!(format!("{err:#}").contains("invalid config"));
}

#[test]
fn should_list_only_patterns_that_do_not_compile() {
    let config = cortexmem::config::RedactionConfig {
        enabled: true,
        extra_patterns: vec!["FAKE-[0-9]{4}".into(), "(".into()],
    };

    let err = format!("{:#}", config.validate().unwrap_err());

    assert!(err.contains("\"(\""), "{err}");
    assert!(!err.contains("FAKE-[0-9]{4}"), "{err}");
}

#[test]
fn should_load_defaults_strictly_when_file_is_missing() {
    let dir = tempfile::tempdir().unwrap();

    let config =
        cortexmem::config::Config::try_load_from_path(Some(&dir.path().join("absent.toml")))
            .unwrap();

    assert!(config.redaction.enabled);
}

#[test]
fn should_parse_detection_section_from_toml_file() {
    let mut f = NamedTempFile::new().unwrap();
    writeln!(f, "[detection]").unwrap();
    writeln!(f, "extra_patterns = [\"FAKEDETECT-[0-9]{{4}}\"]").unwrap();

    let config = cortexmem::config::Config::try_load_from_path(Some(f.path())).unwrap();

    assert_eq!(config.detection.extra_patterns, vec!["FAKEDETECT-[0-9]{4}"]);
    assert!(config.redaction.extra_patterns.is_empty());
}

#[test]
fn should_refuse_strict_load_when_a_detection_pattern_is_invalid() {
    let mut f = NamedTempFile::new().unwrap();
    writeln!(f, "[detection]").unwrap();
    writeln!(f, "extra_patterns = [\"(\"]").unwrap();

    let err = cortexmem::config::Config::try_load_from_path(Some(f.path())).unwrap_err();

    assert!(format!("{err:#}").contains("invalid [detection] extra_patterns"));
}

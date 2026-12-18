use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BROKEN_CONFIG: &str = "[redaction]\nextra_patterns = [\"FAKE-(unclosed\"]\n";

fn config_dir(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support")
    } else {
        home.join(".config")
    }
}

fn run_with_broken_patterns(args: &[&str]) -> Output {
    let home = tempfile::tempdir().unwrap();
    let dir = config_dir(home.path()).join("cortexmem");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.toml"), BROKEN_CONFIG).unwrap();
    run_isolated(home.path(), args)
}

fn run_isolated(home: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cortexmem"));
    command.args(args).current_dir(home).env_remove("RUST_LOG");
    let vars = [
        ("HOME", home.to_path_buf()),
        ("XDG_CONFIG_HOME", config_dir(home)),
        ("CORTEXMEM_DB", home.join("data").join("cortexmem.db")),
    ];
    for (name, value) in vars {
        command.env(name, value);
    }
    command.output().unwrap()
}

#[test]
fn should_refuse_save_export_and_git_sync_when_extra_pattern_is_invalid() {
    let commands: [&[&str]; 6] = [
        &["save", "--title", "t", "--content", "FAKE-123 note"],
        &["export", "--output", "unused.json"],
        &["git-sync", "run"],
        &["git-sync", "status"],
        &["auto-tag"],
        &["secrets", "list"],
    ];

    for args in commands {
        let output = run_with_broken_patterns(args);

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?} succeeded");
        assert!(stderr.contains("FAKE-(unclosed"), "{args:?}: {stderr}");
    }
}

#[test]
fn should_reject_yes_combined_with_dry_run_on_import_and_project_merge() {
    let commands: [&[&str]; 2] = [
        &["import", "dump.json", "--replace", "--dry-run", "--yes"],
        &["project", "merge", "old", "new", "--dry-run", "--yes"],
    ];

    for args in commands {
        let output = Command::new(env!("CARGO_BIN_EXE_cortexmem"))
            .args(args)
            .output()
            .unwrap();

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?} succeeded");
        assert!(stderr.contains("cannot be used with"), "{args:?}: {stderr}");
    }
}

fn seed_observation(home: &Path, content: &str) {
    let path = home.join("data").join("cortexmem.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let db = cortexmem::db::Database::open(&path).unwrap();
    db.insert_observation(&cortexmem::db::NewObservation {
        project: "proj".into(),
        title: "deploy".into(),
        content: content.into(),
        obs_type: "config".into(),
        concepts: None,
        facts: None,
        files: None,
        topic_key: None,
        scope: "project".into(),
        session_id: None,
    })
    .unwrap();
}

fn stdout_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn should_export_after_allowing_the_row_the_gate_refused() {
    let home = tempfile::tempdir().unwrap();
    seed_observation(home.path(), "docs example DB_PASSWORD=Example123");

    let refused = run_isolated(home.path(), &["export", "--output", "out.json"]);
    let allowed = run_isolated(
        home.path(),
        &["secrets", "allow", "1", "--reason", "docs placeholder"],
    );
    let exported = run_isolated(home.path(), &["export", "--output", "out.json"]);
    let listed = run_isolated(home.path(), &["secrets", "list"]);

    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success());
    assert!(stderr.contains("cortexmem secrets allow 1"), "{stderr}");
    assert!(stdout_of(&allowed).contains("Allowed through the secret gates: 1"));
    assert!(
        exported.status.success(),
        "{}",
        String::from_utf8_lossy(&exported.stderr)
    );
    assert!(stdout_of(&listed).contains("1 (active"));
}

#[test]
fn should_preview_a_masked_diff_for_scrub_ids() {
    let home = tempfile::tempdir().unwrap();
    seed_observation(home.path(), "use DB_PASSWORD=FakePassw0rd now");

    let preview = run_isolated(home.path(), &["scrub", "--ids", "1,session:9", "--dry-run"]);

    let text = stdout_of(&preview);
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    assert!(
        text.contains("DB_PASSWORD=[REDACTED:secret_assignment] now"),
        "{text}"
    );
    assert!(
        text.contains("was: use DB_PASSWORD=F*********** now"),
        "{text}"
    );
    assert!(text.contains("not found: session:9"), "{text}");
    assert!(!text.contains("FakePassw0rd"));
}

#[test]
fn should_fail_scrub_for_a_project_that_does_not_exist() {
    let home = tempfile::tempdir().unwrap();
    seed_observation(home.path(), "plain note");

    let output = run_isolated(home.path(), &["scrub", "--project", "nope", "--dry-run"]);

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("project 'nope' not found"));
}

#[test]
fn should_run_git_sync_in_the_directory_given_to_init() {
    let home = tempfile::tempdir().unwrap();
    let custom = home.path().join("custom-sync");
    let custom_arg = custom.to_string_lossy().into_owned();

    let init = run_isolated(home.path(), &["git-sync", "init", "--path", &custom_arg]);
    let status = run_isolated(home.path(), &["git-sync", "status", "--project", "demo"]);

    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let text = stdout_of(&status);
    assert!(
        text.contains(&format!("Sync directory: {custom_arg}")),
        "{text}"
    );
    assert!(text.contains("Initialized: yes"), "{text}");
}

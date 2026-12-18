use std::path::Path;

use anyhow::Result;

use crate::config::Config;
use crate::db::{Database, NEVER_SYNCED_AS_OF};
use crate::memory::allowlist::Allowlist;
use crate::memory::detect::Detector;
use crate::memory::gate::{Allowance, RowRef};
use crate::memory::redact::Redactor;
use crate::sync::git;

use crate::project::ProjectAliases;

use super::{db_path, detect_project, load_config, project_aliases};

const SYNC_DIR_META_KEY: &str = "git_sync_dir";

/// Sync directory chosen with `git-sync init --path`, else the default next to the database.
fn sync_dir_for(db: &Database) -> std::path::PathBuf {
    db.get_meta(SYNC_DIR_META_KEY)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(default_sync_dir)
}

fn remember_sync_dir(db: &Database, path: Option<&Path>) -> Result<()> {
    match path {
        Some(path) => {
            let absolute = std::path::absolute(path)?;
            db.set_meta(SYNC_DIR_META_KEY, &absolute.to_string_lossy())
        }
        None => db.delete_meta(SYNC_DIR_META_KEY),
    }
}

/// Default sync directory: sits next to the database file.
fn default_sync_dir() -> std::path::PathBuf {
    db_path()
        .parent()
        .map(|p| p.join("git-sync"))
        .unwrap_or_else(|| std::path::PathBuf::from("git-sync"))
}

fn open_db() -> Result<Database> {
    let path = db_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Database::open(&path)
}

fn resolve_project(
    explicit: Option<&str>,
    aliases: &ProjectAliases,
    detect: impl FnOnce() -> String,
) -> String {
    match explicit {
        Some(name) => aliases.canonicalize(name),
        None => detect(),
    }
}

fn sync_project(explicit: Option<&str>) -> String {
    resolve_project(explicit, &project_aliases(), detect_project)
}

fn mask_remote_credentials(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..authority_end].rfind('@') {
        Some(at) => format!("{scheme}://***@{}", &rest[at + 1..]),
        None => url.to_string(),
    }
}

/// Store a failed cycle's error (secrets masked) on the project's git sync row so
/// `git-sync status` can show it; the checkpoint itself is left untouched.
fn record_sync_failure(db: &Database, detector: &Detector, project: &str, error: &anyhow::Error) {
    let message = detector.redact(&format!("{error:#}")).text;
    if let Err(record_error) = db.record_sync_error(&git::git_sync_state_key(project), &message) {
        tracing::warn!("Could not record git-sync failure for '{project}': {record_error:#}");
    }
}

struct SyncSecrets {
    redactor: Redactor,
    detector: Detector,
}

impl SyncSecrets {
    fn from_config(config: &Config) -> Self {
        let redactor = Redactor::from_config(&config.redaction);
        let detector = Detector::new(&redactor, &config.detection);
        Self { redactor, detector }
    }
}

fn sync_and_record(
    db: &Database,
    target: &git::GitSyncTarget<'_>,
    secrets: &SyncSecrets,
    allowance: &dyn Allowance,
) -> Result<(usize, usize)> {
    let result = git::sync_via_git_with(
        db,
        target,
        &git::GitSyncSecrets {
            redactor: &secrets.redactor,
            detector: &secrets.detector,
            allowance,
        },
    );
    if let Err(error) = &result {
        record_sync_failure(db, &secrets.detector, target.project, error);
    }
    result
}

/// Initialize a git sync repository (clone remote or init local).
pub fn run_sync_init(repo: Option<&str>, path: Option<&Path>) -> Result<()> {
    let sync_dir = path
        .map(std::path::PathBuf::from)
        .unwrap_or_else(default_sync_dir);

    git::init_sync_repo(&sync_dir, repo)?;
    remember_sync_dir(&open_db()?, path)?;

    println!("Git sync repo initialized at {}", sync_dir.display());
    if let Some(url) = repo {
        println!("Remote: {}", mask_remote_credentials(url));
    }
    Ok(())
}

/// Run a single sync cycle: secret scan, pull, import, publish changed rows, push.
/// `allow_ids` lets those rows through the secret gate for this run only.
pub fn run_sync(project: Option<&str>, allow_ids: &[RowRef]) -> Result<()> {
    let config = load_config()?;
    let db = open_db()?;
    let project = sync_project(project);
    let sync_dir = sync_dir_for(&db);

    if !sync_dir.join(".git").exists() {
        anyhow::bail!("Git sync repo not initialized. Run `cortexmem git-sync init` first.");
    }

    let target = git::GitSyncTarget {
        sync_dir: &sync_dir,
        project: &project,
    };
    let secrets = SyncSecrets::from_config(&config);
    let allowlist = Allowlist::load(&db, allow_ids)?;
    let (exported, imported) = sync_and_record(&db, &target, &secrets, &allowlist)?;
    println!("Sync complete: {exported} observations exported, {imported} imported");
    if let Some(hint) = crate::memory::embedding_hint_for_model(&db, &config.embedding.model)? {
        println!("{hint}");
    }
    Ok(())
}

/// Show current git sync status for a project from the sync_state table.
pub fn run_sync_status(project: Option<&str>) -> Result<()> {
    load_config()?;
    let db = open_db()?;
    let project = sync_project(project);
    println!("{}", format_sync_status(&db, &sync_dir_for(&db), &project)?);
    Ok(())
}

pub(crate) fn format_sync_status(db: &Database, sync_dir: &Path, project: &str) -> Result<String> {
    let initialized = if sync_dir.join(".git").exists() {
        "yes"
    } else {
        "no"
    };
    let mut lines = vec![
        format!("Sync directory: {}", sync_dir.display()),
        format!("Initialized: {initialized}"),
        format!("Project: {project}"),
    ];
    match db.get_sync_state(&git::git_sync_state_key(project))? {
        Some(state) => {
            if state.updated_at == NEVER_SYNCED_AS_OF {
                lines.push("No successful sync recorded yet.".to_string());
            } else {
                lines.push(format!(
                    "Last sync checkpoint: observation id {} at {} UTC",
                    state.last_pushed_seq, state.updated_at
                ));
            }
            if let Some(err) = state.last_error {
                lines.push(format!("Last error: {err}"));
            }
        }
        None => lines.push("No sync state recorded yet.".to_string()),
    }
    Ok(lines.join("\n"))
}

const MAX_BACKOFF_SECS: u64 = 3600;
const MAX_BACKOFF_DOUBLINGS: u32 = 6;

/// Delay before the next auto-sync attempt: the interval, doubled for each consecutive failure
/// and capped at an hour (or the interval itself when that is longer).
fn auto_sync_delay(interval: u64, consecutive_failures: u32) -> std::time::Duration {
    let doublings = consecutive_failures.min(MAX_BACKOFF_DOUBLINGS);
    let backoff = interval.saturating_mul(1 << doublings);
    std::time::Duration::from_secs(backoff.min(MAX_BACKOFF_SECS.max(interval)))
}

fn run_auto_cycle(
    target: &git::GitSyncTarget<'_>,
    secrets: &SyncSecrets,
) -> Result<(usize, usize)> {
    let db = open_db()?;
    let allowlist = Allowlist::load(&db, &[])?;
    sync_and_record(&db, target, secrets, &allowlist)
}

/// Run auto-sync on an interval (seconds). Loops forever; a failed cycle (database busy, git or
/// network error, secret gate) is printed to stderr and retried with exponential backoff.
pub async fn run_sync_auto(interval: u64, project: Option<&str>) -> Result<()> {
    let secrets = SyncSecrets::from_config(&load_config()?);
    let project = sync_project(project);
    let sync_dir = sync_dir_for(&open_db()?);

    if !sync_dir.join(".git").exists() {
        anyhow::bail!("Git sync repo not initialized. Run `cortexmem git-sync init` first.");
    }

    println!(
        "Auto-sync started for project '{}' (every {interval}s). Press Ctrl+C to stop.",
        project
    );

    let target = git::GitSyncTarget {
        sync_dir: &sync_dir,
        project: &project,
    };
    let mut failures: u32 = 0;
    loop {
        match run_auto_cycle(&target, &secrets) {
            Ok((exported, imported)) => {
                failures = 0;
                println!("Sync: {exported} exported, {imported} imported");
            }
            Err(e) => {
                failures = failures.saturating_add(1);
                let delay = auto_sync_delay(interval, failures);
                eprintln!("Sync error: {e:#} (retrying in {}s)", delay.as_secs());
            }
        }
        tokio::time::sleep(auto_sync_delay(interval, failures)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::SyncCheckpoint;

    #[test]
    fn should_wait_the_interval_when_last_cycle_succeeded() {
        assert_eq!(auto_sync_delay(300, 0).as_secs(), 300);
    }

    #[test]
    fn should_double_the_delay_per_consecutive_failure_up_to_an_hour() {
        let delays: Vec<u64> = (1..=6).map(|n| auto_sync_delay(300, n).as_secs()).collect();

        assert_eq!(delays, vec![600, 1200, 2400, 3600, 3600, 3600]);
    }

    #[test]
    fn should_never_wait_less_than_a_long_interval() {
        assert_eq!(auto_sync_delay(7200, 3).as_secs(), 7200);
    }

    #[test]
    fn should_canonicalize_explicit_project_through_aliases() {
        let map = [("myapp-*".to_string(), "myapp".to_string())]
            .into_iter()
            .collect();
        let aliases = ProjectAliases::new(&map);

        let project = resolve_project(Some("myapp-wt"), &aliases, || "detected".into());

        assert_eq!(project, "myapp");
    }

    #[test]
    fn should_detect_project_when_none_is_given() {
        let project = resolve_project(None, &ProjectAliases::default(), || "detected".into());

        assert_eq!(project, "detected");
    }

    #[test]
    fn should_mask_credentials_in_remote_url() {
        let masked = mask_remote_credentials(concat!(
            "https://user:glpat-",
            "FAKEfakeFAKEfake1234@gitlab.example.com/org/repo.git"
        ));

        assert_eq!(masked, "https://***@gitlab.example.com/org/repo.git");
    }

    #[test]
    fn should_keep_remote_url_without_credentials() {
        let url = "git@gitlab.example.com:org/repo.git";

        assert_eq!(mask_remote_credentials(url), url);
        assert_eq!(
            mask_remote_credentials("https://gitlab.example.com/org/a@b.git"),
            "https://gitlab.example.com/org/a@b.git"
        );
    }

    #[test]
    fn should_report_checkpoint_of_explicit_project() {
        let db = Database::open_in_memory().unwrap();
        db.record_sync_checkpoint(
            &git::git_sync_state_key("myproject"),
            &SyncCheckpoint {
                cursor: 42,
                as_of: "2026-12-16 10:00:00".into(),
            },
        )
        .unwrap();

        let status = format_sync_status(&db, Path::new("/nonexistent"), "myproject").unwrap();

        assert!(status.contains("Project: myproject"));
        assert!(status.contains("observation id 42 at 2026-12-16 10:00:00 UTC"));
    }

    #[test]
    fn should_show_last_error_and_keep_checkpoint_after_failed_cycle() {
        let db = Database::open_in_memory().unwrap();
        let key = git::git_sync_state_key("myproject");
        db.record_sync_checkpoint(
            &key,
            &SyncCheckpoint {
                cursor: 42,
                as_of: "2026-12-16 10:00:00".into(),
            },
        )
        .unwrap();

        record_sync_failure(
            &db,
            &Detector::default(),
            "myproject",
            &anyhow::anyhow!("push rejected"),
        );

        let status = format_sync_status(&db, Path::new("/nonexistent"), "myproject").unwrap();
        assert!(status.contains("observation id 42 at 2026-12-16 10:00:00 UTC"));
        assert!(status.contains("Last error: push rejected"));
    }

    #[test]
    fn should_show_error_of_project_whose_first_cycle_failed() {
        let db = Database::open_in_memory().unwrap();

        record_sync_failure(
            &db,
            &Detector::default(),
            "fresh",
            &anyhow::anyhow!("remote unreachable"),
        );

        let status = format_sync_status(&db, Path::new("/nonexistent"), "fresh").unwrap();
        assert!(status.contains("No successful sync recorded yet."));
        assert!(status.contains("Last error: remote unreachable"));
    }

    #[test]
    fn should_mask_credentials_in_recorded_sync_error() {
        let db = Database::open_in_memory().unwrap();

        record_sync_failure(
            &db,
            &Detector::default(),
            "proj",
            &anyhow::anyhow!("unable to access 'https://user:FakePassw0rd@git.example.com/r.git'"),
        );

        let state = db
            .get_sync_state(&git::git_sync_state_key("proj"))
            .unwrap()
            .unwrap();
        assert!(!state.last_error.unwrap().contains("FakePassw0rd"));
    }

    #[test]
    fn should_mask_extra_pattern_secrets_in_recorded_sync_error_when_redaction_is_disabled() {
        let db = Database::open_in_memory().unwrap();
        let detector = Detector::from_config(
            &crate::config::RedactionConfig {
                enabled: false,
                extra_patterns: vec![r"INTERNAL-\d{6}".into()],
            },
            &crate::config::DetectionConfig::default(),
        );

        record_sync_failure(
            &db,
            &detector,
            "proj",
            &anyhow::anyhow!("push to INTERNAL-123456 rejected"),
        );

        let state = db
            .get_sync_state(&git::git_sync_state_key("proj"))
            .unwrap()
            .unwrap();
        assert!(!state.last_error.unwrap().contains("INTERNAL-123456"));
    }

    #[test]
    fn should_use_the_directory_given_to_init_until_init_runs_without_path() {
        let db = Database::open_in_memory().unwrap();
        let custom = std::env::temp_dir().join("cortexmem-custom-sync");

        remember_sync_dir(&db, Some(&custom)).unwrap();
        let chosen = sync_dir_for(&db);
        remember_sync_dir(&db, None).unwrap();

        assert_eq!(chosen, custom);
        assert_eq!(sync_dir_for(&db), default_sync_dir());
    }

    #[test]
    fn should_report_no_state_for_project_never_synced() {
        let db = Database::open_in_memory().unwrap();

        let status = format_sync_status(&db, Path::new("/nonexistent"), "other").unwrap();

        assert!(status.contains("No sync state recorded yet."));
    }
}

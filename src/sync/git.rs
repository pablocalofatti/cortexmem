use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::config::DetectionConfig;
use crate::db::Database;
use crate::db::Observation;
use crate::db::Session;
use crate::db::{GIT_SYNC_STATE_PREFIX, SyncCheckpoint};
use crate::memory::allowlist::Allowlist;
use crate::memory::detect::Detector;
use crate::memory::gate::{Allowance, GateAction, GateReport, scan_rows};
use crate::memory::redact::Redactor;
use crate::memory::transfer::{SyncedImport, SyncedRows, import_synced_rows};
use crate::project::GIT_ENV_OVERRIDES;

const CHUNKS_DIR: &str = "chunks";

#[derive(Debug, Error)]
pub enum GitSyncError {
    #[error("{}", .report.refusal(GateAction::GitSync))]
    SecretsFound {
        observation_ids: Vec<i64>,
        session_ids: Vec<i64>,
        report: GateReport,
    },
    #[error(
        "refusing to git-sync: invalid project name {name:?}; allowed characters are A-Z a-z 0-9 . _ -; rename it with `cortexmem project merge {name:?} <new-name>` or map it with [projects.aliases]"
    )]
    InvalidProjectName { name: String },
    #[error("refusing to clone sync remote {url:?}: a URL must not start with '-'")]
    InvalidRemoteUrl { url: String },
    #[error("refusing to git-sync: {path:?} is a symbolic link")]
    SymlinkedPath { path: PathBuf },
}

pub struct GitSyncTarget<'a> {
    pub sync_dir: &'a Path,
    pub project: &'a str,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SyncChunk {
    pub chunk_id: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub project: String,
    pub exported_at: String,
    pub observations: Vec<Observation>,
    pub sessions: Vec<Session>,
}

pub fn validate_project_name(name: &str) -> Result<(), GitSyncError> {
    let allowed = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if name.is_empty() || !allowed || name == "." || name == ".." {
        return Err(GitSyncError::InvalidProjectName {
            name: name.to_string(),
        });
    }
    Ok(())
}

pub fn git_sync_state_key(project: &str) -> String {
    format!("{GIT_SYNC_STATE_PREFIX}{project}")
}

fn source_host() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "unknown".to_string())
}

fn new_chunk(project: &str, author: Option<String>) -> SyncChunk {
    SyncChunk {
        chunk_id: uuid::Uuid::new_v4().to_string(),
        source: source_host(),
        author,
        project: project.to_string(),
        exported_at: chrono::Utc::now().to_rfc3339(),
        observations: Vec::new(),
        sessions: Vec::new(),
    }
}

pub(crate) fn home_relative_directory(directory: &str, home: Option<&Path>) -> String {
    let Some(home) = home else {
        return directory.to_string();
    };
    match Path::new(directory).strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => directory.to_string(),
    }
}

fn redact_home_directories(sessions: &mut [Session]) {
    let home = dirs::home_dir();
    for session in sessions {
        session.directory = home_relative_directory(&session.directory, home.as_deref());
    }
}

#[derive(Serialize)]
struct RevisionKey<'a> {
    project: &'a str,
    topic_key: Option<&'a str>,
    obs_type: &'a str,
    title: &'a str,
    content_hash: &'a str,
    concepts: Option<&'a [String]>,
    facts: Option<&'a [String]>,
    files: Option<&'a [String]>,
    scope: &'a str,
    revision_count: i64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    deleted: bool,
}

fn revision_fingerprint(obs: &Observation) -> String {
    let key = RevisionKey {
        project: &obs.project,
        topic_key: obs.topic_key.as_deref(),
        obs_type: &obs.obs_type,
        title: &obs.title,
        content_hash: &obs.content_hash,
        concepts: obs.concepts.as_deref(),
        facts: obs.facts.as_deref(),
        files: obs.files.as_deref(),
        scope: &obs.scope,
        revision_count: obs.revision_count,
        deleted: obs.deleted_at.is_some(),
    };
    let encoded = serde_json::to_vec(&key).unwrap_or_default();
    format!("{:x}", Sha256::digest(&encoded))
}

struct PendingRows<'a> {
    project: &'a str,
    since: Option<&'a SyncCheckpoint>,
    imported_ids: &'a HashSet<i64>,
}

fn unpublished_changes(db: &Database, pending: &PendingRows<'_>) -> Result<Vec<Observation>> {
    let changed = db.list_observations_changed_since(pending.project, pending.since)?;
    let mut unpublished = Vec::with_capacity(changed.len());
    for obs in changed {
        if pending.imported_ids.contains(&obs.id)
            || db.has_published_revision(&revision_fingerprint(&obs))?
        {
            continue;
        }
        unpublished.push(obs);
    }
    Ok(unpublished)
}

fn create_pending_chunk(
    db: &Database,
    pending: &PendingRows<'_>,
    author: Option<String>,
) -> Result<SyncChunk> {
    let projects = [pending.project.to_string()];
    let mut chunk = new_chunk(pending.project, author);
    chunk.observations = unpublished_changes(db, pending)?;
    let referenced: HashSet<i64> = chunk
        .observations
        .iter()
        .filter_map(|o| o.session_id)
        .collect();
    chunk.sessions = db.list_sessions_for_projects(&projects)?;
    chunk.sessions.retain(|s| referenced.contains(&s.id));
    redact_home_directories(&mut chunk.sessions);
    Ok(chunk)
}

/// Secret handling for one git-sync cycle: `redactor` applies tier 1 to imported rows and
/// `detector` gates the rows about to be published, letting `allowance` rows through.
pub struct GitSyncSecrets<'a> {
    pub redactor: &'a Redactor,
    pub detector: &'a Detector,
    pub allowance: &'a dyn Allowance,
}

fn ensure_no_secrets(secrets: &GitSyncSecrets<'_>, chunk: &SyncChunk) -> Result<()> {
    let report = scan_rows(
        secrets.detector,
        &chunk.sessions,
        &chunk.observations,
        secrets.allowance,
    );
    if report.is_clean() {
        return Ok(());
    }
    Err(GitSyncError::SecretsFound {
        observation_ids: report.observation_ids(),
        session_ids: report.session_ids(),
        report,
    }
    .into())
}

fn rows_for_project(chunk: &SyncChunk, project: Option<&str>) -> (Vec<Session>, Vec<Observation>) {
    let belongs = |p: &str| project.is_none_or(|expected| p == expected);
    let sessions: Vec<Session> = chunk
        .sessions
        .iter()
        .filter(|s| belongs(&s.project))
        .cloned()
        .collect();
    let observations: Vec<Observation> = chunk
        .observations
        .iter()
        .filter(|o| belongs(&o.project))
        .cloned()
        .collect();
    let foreign = chunk.observations.len() - observations.len();
    if foreign > 0 {
        tracing::warn!(
            chunk = chunk.chunk_id,
            skipped = foreign,
            "skipping synced observations that belong to another project"
        );
    }
    (sessions, observations)
}

fn record_imported_revisions(db: &Database, chunk: &SyncChunk, live_ids: &[i64]) -> Result<()> {
    let mut fingerprints: Vec<String> = chunk
        .observations
        .iter()
        .map(revision_fingerprint)
        .collect();
    for id in live_ids {
        if let Some(stored) = db.get_observation(*id)? {
            fingerprints.push(revision_fingerprint(&stored));
        }
    }
    db.record_published_revisions(&fingerprints)
}

fn import_parsed_chunk(
    db: &Database,
    chunk: &SyncChunk,
    project: &str,
    redactor: &Redactor,
) -> Result<SyncedImport> {
    if db.has_sync_chunk(&chunk.chunk_id)? {
        return Ok(SyncedImport::default());
    }

    let (sessions, observations) = rows_for_project(chunk, Some(project));
    let imported = import_synced_rows(
        db,
        redactor,
        &SyncedRows {
            sessions: &sessions,
            observations: &observations,
            chunk_id: Some(&chunk.chunk_id),
        },
    )?;
    if imported.clamped > 0 {
        tracing::warn!(
            chunk = chunk.chunk_id,
            clamped = imported.clamped,
            "clamped future-dated updated_at on synced observations"
        );
    }
    record_imported_revisions(db, chunk, &imported.live_ids)?;
    Ok(imported)
}

fn last_checkpoint(db: &Database, project: &str) -> Result<Option<SyncCheckpoint>> {
    Ok(db
        .get_sync_state(&git_sync_state_key(project))?
        .as_ref()
        .map(SyncCheckpoint::from))
}

fn run_git(sync_dir: &Path, args: &[&str]) -> Result<String> {
    let mut command = Command::new("git");
    command.args(args).current_dir(sync_dir);
    for var in GIT_ENV_OVERRIDES {
        command.env_remove(var);
    }
    let output = command.output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("git {} failed: {stderr}", args.first().unwrap_or(&""));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_succeeds(sync_dir: &Path, args: &[&str]) -> bool {
    run_git(sync_dir, args).is_ok()
}

fn git_author_email(sync_dir: &Path) -> Option<String> {
    run_git(sync_dir, &["config", "user.email"])
        .ok()
        .map(|email| email.trim().to_string())
        .filter(|email| !email.is_empty())
}

fn has_remote(sync_dir: &Path) -> Result<bool> {
    Ok(!run_git(sync_dir, &["remote"])?.trim().is_empty())
}

fn upstream_exists(sync_dir: &Path) -> bool {
    git_succeeds(sync_dir, &["rev-parse", "--verify", "-q", "@{u}"])
}

fn fetch_and_rebase(sync_dir: &Path) -> Result<()> {
    run_git(sync_dir, &["fetch", "-q"])?;
    if !upstream_exists(sync_dir) {
        return Ok(());
    }
    if let Err(e) = run_git(sync_dir, &["pull", "-q", "--rebase"]) {
        if let Err(abort) = run_git(sync_dir, &["rebase", "--abort"]) {
            tracing::warn!("failed to abort rebase: {abort}");
        }
        return Err(e);
    }
    Ok(())
}

fn is_ahead_of_upstream(sync_dir: &Path) -> Result<bool> {
    if !upstream_exists(sync_dir) {
        return Ok(git_succeeds(
            sync_dir,
            &["rev-parse", "--verify", "-q", "HEAD"],
        ));
    }
    let ahead = run_git(sync_dir, &["rev-list", "--count", "@{u}..HEAD"])?;
    Ok(ahead.trim() != "0")
}

fn push_if_ahead(sync_dir: &Path) -> Result<()> {
    if !is_ahead_of_upstream(sync_dir)? {
        return Ok(());
    }
    if let Err(e) = run_git(sync_dir, &["push", "-q"]) {
        tracing::warn!("git push rejected, rebasing and retrying once: {e}");
        fetch_and_rebase(sync_dir)?;
        run_git(sync_dir, &["push", "-q"])?;
    }
    Ok(())
}

fn chunk_relative_path(project: &str, chunk_id: &str) -> PathBuf {
    Path::new(CHUNKS_DIR)
        .join(project)
        .join(format!("{chunk_id}.json"))
}

fn unstage_chunk(sync_dir: &Path, relative: &str) {
    if let Err(e) = run_git(sync_dir, &["rm", "--cached", "-q", "--", relative]) {
        tracing::warn!(chunk = relative, "failed to unstage chunk: {e}");
    }
    if let Err(e) = std::fs::remove_file(sync_dir.join(relative)) {
        tracing::warn!(chunk = relative, "failed to remove chunk file: {e}");
    }
}

fn ensure_not_symlink(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(GitSyncError::SymlinkedPath {
            path: path.to_path_buf(),
        }
        .into()),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn ensure_project_dir_is_real(sync_dir: &Path, project: &str) -> Result<()> {
    let chunks = sync_dir.join(CHUNKS_DIR);
    ensure_not_symlink(&chunks)?;
    ensure_not_symlink(&chunks.join(project))
}

fn commit_chunk(sync_dir: &Path, chunk: &SyncChunk) -> Result<()> {
    let relative_path = chunk_relative_path(&chunk.project, &chunk.chunk_id);
    let relative = relative_path.to_string_lossy();
    let absolute = sync_dir.join(&relative_path);
    ensure_project_dir_is_real(sync_dir, &chunk.project)?;
    if let Some(parent) = absolute.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&absolute, serde_json::to_string_pretty(chunk)?)?;

    if let Err(e) = run_git(sync_dir, &["add", "--", &relative]) {
        unstage_chunk(sync_dir, &relative);
        return Err(e);
    }
    let message = format!("sync: {} chunk {}", chunk.project, chunk.chunk_id);
    if let Err(e) = run_git(sync_dir, &["commit", "-q", "-m", &message, "--", &relative]) {
        unstage_chunk(sync_dir, &relative);
        return Err(e);
    }
    Ok(())
}

fn sorted_chunk_files(chunks_dir: &Path) -> Result<Vec<PathBuf>> {
    if !chunks_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in std::fs::read_dir(chunks_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        if entry.file_type()?.is_symlink() {
            tracing::warn!(chunk = %path.display(), "skipping symlinked chunk");
            continue;
        }
        files.push(path);
    }
    files.sort();
    Ok(files)
}

fn project_chunk_files(target: &GitSyncTarget<'_>) -> Result<Vec<PathBuf>> {
    ensure_project_dir_is_real(target.sync_dir, target.project)?;
    sorted_chunk_files(&target.sync_dir.join(CHUNKS_DIR).join(target.project))
}

fn read_chunk_file(path: &Path) -> Result<SyncChunk> {
    let content = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&content)?)
}

fn read_chunk_or_warn(path: &Path) -> Option<SyncChunk> {
    match read_chunk_file(path) {
        Ok(chunk) => Some(chunk),
        Err(e) => {
            tracing::warn!(chunk = %path.display(), "skipping unreadable chunk: {e}");
            None
        }
    }
}

fn chunk_file_id(path: &Path) -> Option<&str> {
    path.file_stem().and_then(|stem| stem.to_str())
}

fn index_published_revisions(db: &Database, target: &GitSyncTarget<'_>) -> Result<()> {
    if db.revisions_indexed(target.project) {
        return Ok(());
    }
    let mut fingerprints = Vec::new();
    for path in project_chunk_files(target)? {
        if let Some(chunk) = read_chunk_or_warn(&path) {
            fingerprints.extend(chunk.observations.iter().map(revision_fingerprint));
        }
    }
    db.record_published_revisions(&fingerprints)?;
    db.mark_revisions_indexed(target.project)
}

fn import_new_chunks(
    db: &Database,
    target: &GitSyncTarget<'_>,
    redactor: &Redactor,
) -> Result<(usize, HashSet<i64>)> {
    let mut imported = 0;
    let mut imported_ids = HashSet::new();
    for path in project_chunk_files(target)? {
        if let Some(id) = chunk_file_id(&path)
            && db.has_sync_chunk(id)?
        {
            continue;
        }
        let Some(chunk) = read_chunk_or_warn(&path) else {
            continue;
        };
        let outcome = import_parsed_chunk(db, &chunk, target.project, redactor)?;
        imported += outcome.observations_imported;
        imported_ids.extend(outcome.live_ids);
        if let Some(id) = chunk_file_id(&path) {
            db.record_sync_chunk(id)?;
        }
    }
    Ok((imported, imported_ids))
}

fn publish_pending_rows(
    db: &Database,
    target: &GitSyncTarget<'_>,
    pending: &PendingRows<'_>,
    secrets: &GitSyncSecrets<'_>,
) -> Result<usize> {
    let author = git_author_email(target.sync_dir);
    let chunk = create_pending_chunk(db, pending, author)?;
    if chunk.observations.is_empty() {
        return Ok(0);
    }
    ensure_no_secrets(secrets, &chunk)?;
    commit_chunk(target.sync_dir, &chunk)?;
    db.record_sync_chunk(&chunk.chunk_id)?;
    let fingerprints: Vec<String> = chunk
        .observations
        .iter()
        .map(revision_fingerprint)
        .collect();
    db.record_published_revisions(&fingerprints)?;
    Ok(chunk.observations.len())
}

/// One sync cycle. Only chunk files not yet recorded in `sync_chunks` are parsed; revisions
/// already published are remembered in the database, so the cost follows the new chunks, not
/// the repository history. Rows imported in this run are never republished, even when this
/// machine's redaction rewrote them.
pub fn sync_via_git(
    db: &Database,
    target: &GitSyncTarget<'_>,
    redactor: &Redactor,
) -> Result<(usize, usize)> {
    let detector = Detector::new(redactor, &DetectionConfig::default());
    let allowlist = Allowlist::load(db, &[])?;
    sync_via_git_with(
        db,
        target,
        &GitSyncSecrets {
            redactor,
            detector: &detector,
            allowance: &allowlist,
        },
    )
}

/// [`sync_via_git`] with an explicit detector and allowance for the publish gate.
pub fn sync_via_git_with(
    db: &Database,
    target: &GitSyncTarget<'_>,
    secrets: &GitSyncSecrets<'_>,
) -> Result<(usize, usize)> {
    validate_project_name(target.project)?;
    let since = last_checkpoint(db, target.project)?;
    index_published_revisions(db, target)?;
    let no_imports = HashSet::new();
    let pending = PendingRows {
        project: target.project,
        since: since.as_ref(),
        imported_ids: &no_imports,
    };
    ensure_no_secrets(secrets, &create_pending_chunk(db, &pending, None)?)?;

    let remote = has_remote(target.sync_dir)?;
    if remote {
        fetch_and_rebase(target.sync_dir)?;
    }
    let (imported, imported_ids) = import_new_chunks(db, target, secrets.redactor)?;
    let checkpoint = db.current_sync_checkpoint(target.project)?;
    let queued = db.list_git_sync_pending(target.project)?;
    let pending = PendingRows {
        imported_ids: &imported_ids,
        ..pending
    };
    let exported = publish_pending_rows(db, target, &pending, secrets)?;
    db.record_sync_checkpoint(&git_sync_state_key(target.project), &checkpoint)?;
    db.clear_git_sync_pending(&queued)?;
    if remote {
        push_if_ahead(target.sync_dir)?;
    }
    Ok((exported, imported))
}

pub fn init_sync_repo(sync_dir: &Path, remote_url: Option<&str>) -> Result<()> {
    if sync_dir.join(".git").exists() {
        return Ok(());
    }

    if let Some(url) = remote_url.filter(|u| u.starts_with('-')) {
        return Err(GitSyncError::InvalidRemoteUrl {
            url: url.to_string(),
        }
        .into());
    }
    std::fs::create_dir_all(sync_dir)?;
    match remote_url {
        Some(url) => run_git(sync_dir, &["clone", "-q", "--", url, "."])?,
        None => run_git(sync_dir, &["init", "-q"])?,
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_replace_home_prefix_with_tilde() {
        let home = Path::new("/Users/dev");

        assert_eq!(
            home_relative_directory("/Users/dev/work/app", Some(home)),
            "~/work/app"
        );
        assert_eq!(home_relative_directory("/Users/dev", Some(home)), "~");
    }

    #[test]
    fn should_keep_directory_outside_home() {
        let home = Path::new("/Users/dev");

        assert_eq!(
            home_relative_directory("/Users/devops/app", Some(home)),
            "/Users/devops/app"
        );
        assert_eq!(home_relative_directory("/srv/app", None), "/srv/app");
    }
}

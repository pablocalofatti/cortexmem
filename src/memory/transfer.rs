use std::collections::HashSet;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::allowlist::Allowlist;
use super::gate::{GateAction, GateReport, RowRef, scan_rows};
use super::redact::Redactor;
use super::{MemoryManager, REINDEX_REQUIRED_META_KEY, build_search_text_for};
use crate::db::schema::CURRENT_VERSION;
use crate::db::{Database, ExportFilter, ImportBatch, Observation, Session, compute_content_hash};

pub const EXPORT_FORMAT_VERSION: u32 = 2;
const KNOWN_TIERS: [&str; 3] = ["buffer", "working", "core"];
const FALLBACK_TIER: &str = "buffer";
const EXPORT_TIMESTAMP_FORMAT: &str = "%Y-%m-%d %H:%M:%S";
const SINCE_DATE_FORMAT: &str = "%Y-%m-%d";
const EXCLUDE_COMMENT_MARKER: char = '#';

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportData {
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<i64>,
    pub exported_at: String,
    pub project_filter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_id: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filters: Option<AppliedFilters>,
    #[serde(default)]
    pub sessions: Vec<Session>,
    pub observations: Vec<Observation>,
}

impl ExportData {
    pub fn is_partial(&self) -> bool {
        self.partial || self.project_filter.is_some() || self.filters.is_some()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedFilters {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_ids: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_deleted: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ExportOptions {
    pub projects: Vec<String>,
    pub types: Vec<String>,
    pub exclude_ids: Vec<i64>,
    pub since_id: Option<i64>,
    pub since: Option<String>,
    pub scope: Option<String>,
    pub topic_prefix: Option<String>,
    pub exclude_deleted: bool,
    pub allow_secrets: bool,
    /// Rows to let through the secret gate for this export only (tier-1 formats stay blocked).
    pub allow_ids: Vec<RowRef>,
}

impl ExportOptions {
    fn narrows_observations(&self) -> bool {
        !self.types.is_empty()
            || !self.exclude_ids.is_empty()
            || self.since_id.is_some()
            || self.since.is_some()
            || self.scope.is_some()
            || self.topic_prefix.is_some()
    }

    fn applied_filters(&self) -> Option<AppliedFilters> {
        if self.projects.is_empty() && !self.narrows_observations() && !self.exclude_deleted {
            return None;
        }
        Some(AppliedFilters {
            projects: self.projects.clone(),
            types: self.types.clone(),
            exclude_ids: self.exclude_ids.clone(),
            since_id: self.since_id,
            since: self.since.clone(),
            scope: self.scope.clone(),
            topic_prefix: self.topic_prefix.clone(),
            exclude_deleted: self.exclude_deleted,
        })
    }
}

#[derive(Debug, Error)]
pub enum ExportError {
    #[error("{}", .report.refusal(GateAction::Export))]
    SecretsFound {
        observation_ids: Vec<i64>,
        session_ids: Vec<i64>,
        report: GateReport,
    },
    #[error("invalid --since date '{0}': expected YYYY-MM-DD, 'YYYY-MM-DD HH:MM:SS' or RFC 3339")]
    InvalidSince(String),
    #[error("invalid observation id '{0}' in exclude list")]
    InvalidExcludeId(String),
}

pub fn parse_since_date(input: &str) -> Result<String, ExportError> {
    let trimmed = input.trim();
    if let Ok(ts) = chrono::NaiveDateTime::parse_from_str(trimmed, EXPORT_TIMESTAMP_FORMAT) {
        return Ok(ts.format(EXPORT_TIMESTAMP_FORMAT).to_string());
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(trimmed, SINCE_DATE_FORMAT) {
        return Ok(date
            .and_time(chrono::NaiveTime::MIN)
            .format(EXPORT_TIMESTAMP_FORMAT)
            .to_string());
    }
    chrono::DateTime::parse_from_rfc3339(trimmed)
        .map(|ts| ts.naive_utc().format(EXPORT_TIMESTAMP_FORMAT).to_string())
        .map_err(|_| ExportError::InvalidSince(input.to_string()))
}

pub fn parse_exclude_ids(text: &str) -> Result<Vec<i64>, ExportError> {
    text.lines()
        .filter_map(|line| line.split(EXCLUDE_COMMENT_MARKER).next())
        .flat_map(|line| line.split(|c: char| c == ',' || c.is_whitespace()))
        .filter(|token| !token.is_empty())
        .map(|token| {
            token
                .parse::<i64>()
                .map_err(|_| ExportError::InvalidExcludeId(token.to_string()))
        })
        .collect()
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ImportOptions {
    pub replace: bool,
    pub dry_run: bool,
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRejection {
    pub id: i64,
    pub reason: String,
}

#[derive(Debug, Error)]
pub enum ImportError {
    #[error(
        "export schema_version {found} is newer than this build supports ({supported}); upgrade cortexmem"
    )]
    SchemaTooNew { found: i64, supported: i64 },
    #[error(
        "export format_version {found} is newer than this build supports ({supported}); upgrade cortexmem"
    )]
    FormatTooNew { found: u32, supported: u32 },
    #[error("import rejected, nothing was written: {}", format_rejections(.0))]
    InvalidRows(Vec<ImportRejection>),
    #[error(
        "refusing --replace with a partial (filtered or incremental) export: it would delete every row not in the file; pass --force to replace anyway"
    )]
    PartialReplace,
}

pub(crate) fn check_replace_allowed(
    data: &ExportData,
    options: &ImportOptions,
) -> Result<(), ImportError> {
    if options.replace && !options.force && data.is_partial() {
        return Err(ImportError::PartialReplace);
    }
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub dry_run: bool,
    pub replaced: bool,
    pub sessions_imported: usize,
    pub sessions_skipped: usize,
    pub observations_imported: usize,
    pub observations_skipped: usize,
    pub redacted: usize,
    pub embedded: usize,
    pub embed_pending: usize,
    pub rejected: Vec<ImportRejection>,
}

fn format_rejections(rejections: &[ImportRejection]) -> String {
    rejections
        .iter()
        .map(|r| format!("observation {}: {}", r.id, r.reason))
        .collect::<Vec<_>>()
        .join("; ")
}

impl MemoryManager {
    pub fn export_data(&self, options: &ExportOptions) -> Result<ExportData> {
        let high_water = self.db.max_observation_id()?;
        let (sessions, observations) = self.collect_export_rows(options, high_water)?;

        if !options.allow_secrets {
            let allowlist = Allowlist::load(&self.db, &options.allow_ids)?;
            let report = scan_rows(&self.detector, &sessions, &observations, &allowlist);
            if !report.is_clean() {
                return Err(ExportError::SecretsFound {
                    observation_ids: report.observation_ids(),
                    session_ids: report.session_ids(),
                    report,
                }
                .into());
            }
        }

        let filters = options.applied_filters();
        Ok(ExportData {
            version: env!("CARGO_PKG_VERSION").into(),
            format_version: Some(EXPORT_FORMAT_VERSION),
            schema_version: Some(CURRENT_VERSION),
            exported_at: chrono::Utc::now()
                .format(EXPORT_TIMESTAMP_FORMAT)
                .to_string(),
            project_filter: (!options.projects.is_empty()).then(|| options.projects.join(",")),
            max_id: high_water.into_iter().chain(options.since_id).max(),
            partial: filters.is_some(),
            filters,
            sessions,
            observations,
        })
    }

    fn collect_export_rows(
        &self,
        options: &ExportOptions,
        until_id: Option<i64>,
    ) -> Result<(Vec<Session>, Vec<Observation>)> {
        let since = options.since.as_deref().map(parse_since_date).transpose()?;
        let observations = self
            .db
            .list_filtered_observations_for_export(&ExportFilter {
                projects: &options.projects,
                types: &options.types,
                exclude_ids: &options.exclude_ids,
                since_id: options.since_id,
                until_id,
                since: since.as_deref(),
                scope: options.scope.as_deref(),
                topic_prefix: options.topic_prefix.as_deref(),
                include_deleted: !options.exclude_deleted,
            })?;
        let mut sessions = self.db.list_sessions_for_projects(&options.projects)?;
        if options.narrows_observations() {
            let referenced: HashSet<i64> =
                observations.iter().filter_map(|o| o.session_id).collect();
            sessions.retain(|s| referenced.contains(&s.id));
        }
        Ok((sessions, observations))
    }

    pub fn import_data(&self, data: &ExportData, options: &ImportOptions) -> Result<ImportReport> {
        check_header(data)?;
        check_replace_allowed(data, options)?;
        let rejected = validate_observations(&data.observations);
        if !rejected.is_empty() && !options.dry_run {
            return Err(ImportError::InvalidRows(rejected).into());
        }

        let prepared = prepare_import(
            &self.redactor,
            &data.sessions,
            &data.observations,
            &rejected,
        );
        let redacted = prepared.redacted;
        let sessions = prepared.sessions;
        let observations = prepared.observations;

        let outcome = self.db.import_batch(&ImportBatch {
            sessions: &sessions,
            observations: &observations,
            replace: options.replace,
            commit: !options.dry_run,
            chunk_id: None,
        })?;

        let mut report = ImportReport {
            dry_run: options.dry_run,
            replaced: options.replace,
            sessions_imported: outcome.sessions_imported,
            sessions_skipped: outcome.sessions_skipped,
            observations_imported: outcome.observations_imported,
            observations_skipped: outcome.observations_skipped,
            redacted,
            rejected,
            ..ImportReport::default()
        };
        if options.dry_run {
            return Ok(report);
        }

        let (embedded, pending) = self.embed_ids(&outcome.embed_ids)?;
        report.embedded = embedded;
        report.embed_pending = pending;
        if pending > 0 {
            self.db.set_meta(REINDEX_REQUIRED_META_KEY, "true")?;
        }
        Ok(report)
    }

    pub fn embed_missing(&self) -> Result<(usize, usize)> {
        if let Some(message) = self.model_state()?.mismatch_message() {
            anyhow::bail!("{message}; `reindex --missing` would mix models");
        }
        let ids = self.db.list_observation_ids_missing_vectors()?;
        let (embedded, failed) = self.embed_ids(&ids)?;
        if failed == 0 {
            self.db.delete_meta(REINDEX_REQUIRED_META_KEY)?;
        }
        Ok((embedded, failed))
    }

    fn embed_ids(&self, ids: &[i64]) -> Result<(usize, usize)> {
        if ids.is_empty() {
            return Ok((0, 0));
        }
        if !self.embedding_ready() {
            return Ok((0, ids.len()));
        }

        let mut embedded = 0;
        for &id in ids {
            let Some(obs) = self.db.get_observation(id)? else {
                continue;
            };
            let text = build_search_text_for(
                &obs.title,
                &obs.content,
                obs.concepts.as_deref(),
                obs.facts.as_deref(),
            );
            if self.try_embed_text(id, &text) {
                embedded += 1;
            }
        }
        Ok((embedded, ids.len() - embedded))
    }

    fn embedding_ready(&self) -> bool {
        let Some(mgr) = self.embed_mgr.as_ref() else {
            return false;
        };
        if mgr.is_model_available() {
            return true;
        }
        match mgr.download_model() {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("embedding model unavailable, embeddings skipped: {e:#}");
                false
            }
        }
    }
}

struct PreparedImport {
    sessions: Vec<Session>,
    observations: Vec<Observation>,
    redacted: usize,
}

fn prepare_import(
    redactor: &Redactor,
    sessions: &[Session],
    observations: &[Observation],
    rejected: &[ImportRejection],
) -> PreparedImport {
    let rejected_ids: HashSet<i64> = rejected.iter().map(|r| r.id).collect();
    let mut redacted = 0;
    let sessions = sessions
        .iter()
        .map(|s| redact_session(redactor, s, &mut redacted))
        .collect();
    let observations = observations
        .iter()
        .filter(|o| !rejected_ids.contains(&o.id))
        .map(|o| redact_imported_observation(redactor, o, &mut redacted))
        .collect();
    PreparedImport {
        sessions,
        observations,
        redacted,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncedImport {
    pub observations_imported: usize,
    pub live_ids: Vec<i64>,
    pub redacted: usize,
    pub clamped: usize,
    pub rejected: Vec<ImportRejection>,
}

pub fn import_synced(
    db: &Database,
    redactor: &Redactor,
    sessions: &[Session],
    observations: &[Observation],
) -> Result<SyncedImport> {
    import_synced_rows(
        db,
        redactor,
        &SyncedRows {
            sessions,
            observations,
            chunk_id: None,
        },
    )
}

#[derive(Debug, Clone, Copy)]
pub struct SyncedRows<'a> {
    pub sessions: &'a [Session],
    pub observations: &'a [Observation],
    pub chunk_id: Option<&'a str>,
}

pub fn import_synced_rows(
    db: &Database,
    redactor: &Redactor,
    rows: &SyncedRows<'_>,
) -> Result<SyncedImport> {
    let SyncedRows {
        sessions,
        observations,
        chunk_id,
    } = *rows;
    let observations = with_known_tiers(observations);
    let observations = observations.as_ref();
    let rejected = validate_observations(observations);
    for rejection in &rejected {
        tracing::warn!(
            observation = rejection.id,
            reason = %rejection.reason,
            "skipping invalid synced observation"
        );
    }
    let prepared = prepare_import(redactor, sessions, observations, &rejected);
    let outcome = db.import_synced_batch(&ImportBatch {
        sessions: &prepared.sessions,
        observations: &prepared.observations,
        replace: false,
        commit: true,
        chunk_id,
    })?;
    if !outcome.embed_ids.is_empty() {
        db.set_meta(REINDEX_REQUIRED_META_KEY, "true")?;
    }
    Ok(SyncedImport {
        observations_imported: outcome.observations_imported,
        live_ids: outcome.embed_ids,
        redacted: prepared.redacted,
        clamped: outcome.observations_clamped,
        rejected,
    })
}

fn redact_session(redactor: &Redactor, session: &Session, redacted: &mut usize) -> Session {
    let mut session = session.clone();
    let directory = redactor.redact(&session.directory);
    *redacted += directory.count;
    session.directory = directory.text;
    if let Some(summary) = session.summary.as_deref() {
        let redaction = redactor.redact(summary);
        *redacted += redaction.count;
        session.summary = Some(redaction.text);
    }
    session
}

fn redact_imported_observation(
    redactor: &Redactor,
    obs: &Observation,
    redacted: &mut usize,
) -> Observation {
    let mut obs = obs.clone();
    let title = redactor.redact(&obs.title);
    let content = redactor.redact(&obs.content);
    let obs_type = redactor.redact(&obs.obs_type);
    let scope = redactor.redact(&obs.scope);
    *redacted += title.count + content.count + obs_type.count + scope.count;
    obs.title = title.text;
    obs.content = content.text;
    obs.obs_type = obs_type.text;
    obs.scope = scope.text;
    if let Some(topic_key) = obs.topic_key.as_deref() {
        let topic_key = redactor.redact(topic_key);
        *redacted += topic_key.count;
        obs.topic_key = Some(topic_key.text);
    }
    for list in [&mut obs.concepts, &mut obs.facts, &mut obs.files] {
        if let Some(items) = list.as_ref() {
            let (items, count) = redactor.redact_list(items);
            *redacted += count;
            *list = Some(items);
        }
    }
    obs.content_hash = compute_content_hash(&obs.content);
    obs
}

fn check_header(data: &ExportData) -> Result<(), ImportError> {
    if let Some(found) = data.format_version
        && found > EXPORT_FORMAT_VERSION
    {
        return Err(ImportError::FormatTooNew {
            found,
            supported: EXPORT_FORMAT_VERSION,
        });
    }
    if let Some(found) = data.schema_version
        && found > CURRENT_VERSION
    {
        return Err(ImportError::SchemaTooNew {
            found,
            supported: CURRENT_VERSION,
        });
    }
    Ok(())
}

fn is_known_tier(tier: &str) -> bool {
    KNOWN_TIERS.contains(&tier)
}

fn with_known_tiers(observations: &[Observation]) -> std::borrow::Cow<'_, [Observation]> {
    if observations.iter().all(|o| is_known_tier(&o.tier)) {
        return std::borrow::Cow::Borrowed(observations);
    }
    let mapped = observations
        .iter()
        .map(|o| {
            if is_known_tier(&o.tier) {
                return o.clone();
            }
            tracing::warn!(
                observation = o.id,
                tier = %o.tier,
                "importing synced observation with an unknown tier as '{FALLBACK_TIER}'"
            );
            Observation {
                tier: FALLBACK_TIER.to_string(),
                ..o.clone()
            }
        })
        .collect();
    std::borrow::Cow::Owned(mapped)
}

fn validate_observations(observations: &[Observation]) -> Vec<ImportRejection> {
    observations
        .iter()
        .filter_map(|obs| {
            validate_observation(obs).map(|reason| ImportRejection { id: obs.id, reason })
        })
        .collect()
}

fn validate_observation(obs: &Observation) -> Option<String> {
    if !is_known_tier(&obs.tier) {
        return Some(format!("unknown tier '{}'", obs.tier));
    }
    if compute_content_hash(&obs.content) != obs.content_hash {
        return Some("content_hash does not match content".to_string());
    }
    None
}

pub mod allowlist;
pub mod autotag;
mod compact;
mod decay;
mod dedup;
pub mod detect;
pub mod gate;
mod model_state;
pub mod redact;
mod scrub;
pub mod transfer;

pub use compact::{CompactionStats, run_compaction};
pub use dedup::DedupResult;
use model_state::current_embedding_model_state;
pub use model_state::{ModelState, reconcile_embedding_model};
pub use scrub::{ScrubFinding, ScrubOptions, ScrubReport};

use anyhow::Result;

use crate::db::{Database, NewObservation};
use crate::embed::EmbeddingManager;
use detect::Detector;
use redact::Redactor;

const REINDEX_REQUIRED_META_KEY: &str = "reindex_required";

pub(crate) fn embedding_hint_for_model(db: &Database, configured: &str) -> Result<Option<String>> {
    if let ModelState::Mismatch { stored, configured } =
        current_embedding_model_state(db, configured)?
    {
        return Ok(Some(format!(
            "stored vectors use embedding model '{stored}' but config.toml selects '{configured}'; run `cortexmem reindex` to rebuild them"
        )));
    }
    pending_embedding_hint(db)
}

pub fn pending_embedding_hint(db: &Database) -> Result<Option<String>> {
    if db.get_meta(REINDEX_REQUIRED_META_KEY).is_none() {
        return Ok(None);
    }
    let missing = db.list_observation_ids_missing_vectors()?.len();
    if missing == 0 {
        return Ok(None);
    }
    Ok(Some(format!(
        "{missing} observation(s) need embedding; run `cortexmem reindex --missing`"
    )))
}

#[derive(Debug)]
pub struct SaveResult {
    pub id: i64,
    pub dedup_status: DedupResult,
    pub was_embedded: bool,
    pub redacted: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReindexReport {
    pub embedded: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptSaveResult {
    pub id: i64,
    pub redacted: usize,
}

pub struct MemoryManager {
    db: Database,
    embed_mgr: Option<EmbeddingManager>,
    redactor: Redactor,
    detector: Detector,
}

impl MemoryManager {
    pub fn new(db: Database, embed_mgr: Option<EmbeddingManager>) -> Self {
        Self {
            db,
            embed_mgr,
            redactor: Redactor::default(),
            detector: Detector::default(),
        }
    }

    pub fn model_state(&self) -> Result<ModelState> {
        let Some(mgr) = self.embed_mgr.as_ref() else {
            return Ok(ModelState::Matched);
        };
        current_embedding_model_state(&self.db, mgr.model_name())
    }

    pub fn embedding_hint(&self) -> Result<Option<String>> {
        match self.embed_mgr.as_ref() {
            Some(mgr) => embedding_hint_for_model(&self.db, mgr.model_name()),
            None => pending_embedding_hint(&self.db),
        }
    }

    fn flag_unembedded_save(&self, was_embedded: bool) -> Result<()> {
        if was_embedded || self.embed_mgr.is_none() {
            return Ok(());
        }
        self.db.set_meta(REINDEX_REQUIRED_META_KEY, "true")
    }

    fn vectors_allowed(&self) -> bool {
        match self.model_state() {
            Ok(state) => state.allows_vector_writes(),
            Err(e) => {
                tracing::warn!("Failed to read stored embedding model: {e}");
                false
            }
        }
    }

    pub fn search_embed_mgr(&self) -> Option<&EmbeddingManager> {
        if !self.vectors_allowed() {
            return None;
        }
        self.embed_mgr.as_ref()
    }

    pub fn reindex_all(&self) -> Result<ReindexReport> {
        let mgr = self.embed_mgr.as_ref().ok_or_else(|| {
            anyhow::anyhow!("Embedding model is disabled; cannot reindex vectors")
        })?;
        if !mgr.is_model_available() {
            mgr.download_model()?;
        }

        let ids = self.db.list_all_observation_ids()?;
        let mut vectors = Vec::with_capacity(ids.len());
        let mut failed = 0;
        for id in ids {
            let Some(obs) = self.db.get_observation(id)? else {
                continue;
            };
            let text = build_search_text_for(
                &obs.title,
                &obs.content,
                obs.concepts.as_deref(),
                obs.facts.as_deref(),
            );
            match mgr.embed(&text) {
                Ok(embedding) => vectors.push((id, embedding)),
                Err(e) => {
                    tracing::warn!("Failed to embed observation {id}: {e}");
                    failed += 1;
                }
            }
        }

        commit_reindex(&self.db, &vectors, failed, mgr.model_name())
    }

    pub fn with_redactor(mut self, redactor: Redactor) -> Self {
        self.redactor = redactor;
        self
    }

    pub fn with_detector(mut self, detector: Detector) -> Self {
        self.detector = detector;
        self
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    pub fn embed_mgr(&self) -> Option<&EmbeddingManager> {
        self.embed_mgr.as_ref()
    }

    pub fn redactor(&self) -> &Redactor {
        &self.redactor
    }

    pub fn save_observation(&self, obs: &NewObservation) -> Result<SaveResult> {
        let (obs, redacted) = self.redact_observation(obs);
        let obs = self.maybe_autotag(&obs);
        let dedup_status = dedup::check_dedup(&self.db, &obs)?;

        match &dedup_status {
            DedupResult::HashMatch(existing_id) => {
                // Exact duplicate within window — skip, return existing
                Ok(SaveResult {
                    id: *existing_id,
                    dedup_status,
                    was_embedded: false,
                    redacted,
                })
            }
            DedupResult::TopicKeyUpsert(existing_id) => {
                self.db.remove_from_fts(*existing_id).ok();
                let id = self.db.upsert_observation(&obs)?;
                self.db.sync_observation_to_fts(id)?;

                let was_embedded = self.try_embed_observation(id, &obs);
                self.flag_unembedded_save(was_embedded)?;

                Ok(SaveResult {
                    id,
                    dedup_status,
                    was_embedded,
                    redacted,
                })
            }
            DedupResult::NewContent => {
                // Insert new observation
                let id = self.db.insert_observation(&obs)?;

                // Sync FTS
                self.db.sync_observation_to_fts(id)?;

                let was_embedded = self.try_embed_observation(id, &obs);
                self.flag_unembedded_save(was_embedded)?;

                Ok(SaveResult {
                    id,
                    dedup_status,
                    was_embedded,
                    redacted,
                })
            }
        }
    }

    pub fn save_prompt(
        &self,
        session_id: Option<i64>,
        content: &str,
        project: Option<&str>,
    ) -> Result<PromptSaveResult> {
        let redaction = self.redactor.redact(content);
        let id = self
            .db
            .insert_prompt(session_id, &redaction.text, project)?;
        Ok(PromptSaveResult {
            id,
            redacted: redaction.count,
        })
    }

    pub fn record_search_feedback(
        &self,
        query: &str,
        observation_id: i64,
        session_id: Option<i64>,
    ) -> Result<()> {
        let redaction = self.redactor.redact(query);
        self.db
            .record_search_feedback(&redaction.text, observation_id, session_id)
    }

    pub fn scrub(&self, options: &ScrubOptions) -> Result<ScrubReport> {
        if !options.ids.is_empty() {
            return self.scrub_rows(options.dry_run, &options.ids);
        }
        let projects = options.project.clone().map(|p| vec![p]);
        self.scrub_projects(options.dry_run, projects.as_deref())
    }

    pub fn scrub_projects(
        &self,
        dry_run: bool,
        projects: Option<&[String]>,
    ) -> Result<ScrubReport> {
        let (plan, report) = scrub::build_plan(&self.db, &self.redactor, projects)?;
        self.apply_scrub(plan, report, dry_run)
    }

    /// Scrub only `rows` with the tier-1 formats and the gate heuristics, so a row a gate
    /// refused can be cleaned without touching anything else.
    pub fn scrub_rows(&self, dry_run: bool, rows: &[gate::RowRef]) -> Result<ScrubReport> {
        let (plan, report) = scrub::build_targeted_plan(&self.db, &self.detector, rows)?;
        self.apply_scrub(plan, report, dry_run)
    }

    fn apply_scrub(
        &self,
        plan: crate::db::ScrubPlan,
        mut report: ScrubReport,
        dry_run: bool,
    ) -> Result<ScrubReport> {
        report.dry_run = dry_run;
        if dry_run {
            return Ok(report);
        }
        if plan.is_empty() {
            report.purged = self.purge_freed_pages();
            return Ok(report);
        }

        self.db.apply_scrub_plan(&plan)?;
        report.purged = self.purge_freed_pages();
        self.reembed_scrubbed(&plan, &mut report)?;
        if report.reindex_required {
            self.db.set_meta(REINDEX_REQUIRED_META_KEY, "true")?;
        }
        Ok(report)
    }

    fn reembed_scrubbed(
        &self,
        plan: &crate::db::ScrubPlan,
        report: &mut ScrubReport,
    ) -> Result<()> {
        for obs in &plan.observations {
            let Some(current) = self.db.get_observation(obs.id)? else {
                continue;
            };
            if current.deleted_at.is_some() {
                continue;
            }
            let search_text = build_search_text_for(
                &current.title,
                &current.content,
                current.concepts.as_deref(),
                current.facts.as_deref(),
            );
            if self.try_embed_text(obs.id, &search_text) {
                report.reembedded += 1;
            } else {
                report.reindex_required = true;
            }
        }
        Ok(())
    }

    fn purge_freed_pages(&self) -> bool {
        match self.db.purge_freed_pages() {
            Ok(complete) => complete,
            Err(e) => {
                tracing::warn!("scrub could not purge freed database pages: {e}");
                false
            }
        }
    }

    fn redact_observation(&self, obs: &NewObservation) -> (NewObservation, usize) {
        let mut obs = obs.clone();
        let title = self.redactor.redact(&obs.title);
        let content = self.redactor.redact(&obs.content);
        let obs_type = self.redactor.redact(&obs.obs_type);
        let scope = self.redactor.redact(&obs.scope);
        let mut count = title.count + content.count + obs_type.count + scope.count;
        obs.title = title.text;
        obs.content = content.text;
        obs.obs_type = obs_type.text;
        obs.scope = scope.text;
        if let Some(topic_key) = obs.topic_key.as_deref() {
            let topic_key = self.redactor.redact(topic_key);
            count += topic_key.count;
            obs.topic_key = Some(topic_key.text);
        }
        for list in [&mut obs.concepts, &mut obs.facts, &mut obs.files] {
            if let Some(items) = list.as_ref() {
                let (redacted, n) = self.redactor.redact_list(items);
                *list = Some(redacted);
                count += n;
            }
        }
        (obs, count)
    }

    fn maybe_autotag(&self, obs: &NewObservation) -> NewObservation {
        let mut obs = obs.clone();

        if obs.concepts.is_none() || obs.concepts.as_ref().is_some_and(|c| c.is_empty()) {
            let text = format!("{} {}", obs.title, obs.content);
            let keywords = autotag::extract_safe_keywords(
                &text,
                autotag::DEFAULT_KEYWORD_LIMIT,
                &self.detector,
            );
            if !keywords.is_empty() {
                obs.concepts = Some(keywords);
            }
        }

        if obs.facts.is_none() || obs.facts.as_ref().is_some_and(|f| f.is_empty()) {
            let facts = autotag::extract_facts(&obs.content, 3);
            if !facts.is_empty() {
                obs.facts = Some(facts);
            }
        }

        obs
    }

    fn try_embed_observation(&self, id: i64, obs: &NewObservation) -> bool {
        let search_text = build_search_text_for(
            &obs.title,
            &obs.content,
            obs.concepts.as_deref(),
            obs.facts.as_deref(),
        );
        self.try_embed_text(id, &search_text)
    }

    fn try_embed_text(&self, id: i64, search_text: &str) -> bool {
        if !self.vectors_allowed() {
            return false;
        }
        let Some(ref mgr) = self.embed_mgr else {
            return false;
        };

        if !mgr.is_model_available() {
            tracing::info!("Embedding model not loaded — downloading on first use...");
            if mgr.download_model().is_err() {
                return false;
            }
        }

        match mgr.embed(search_text) {
            Ok(embedding) => {
                // Delete existing vector (if upsert) then insert new
                self.db.delete_vector(id).ok();
                self.db.insert_vector(id, &embedding).is_ok()
            }
            Err(_) => false,
        }
    }
}

fn commit_reindex(
    db: &Database,
    vectors: &[(i64, Vec<f32>)],
    failed: usize,
    model: &str,
) -> Result<ReindexReport> {
    if vectors.is_empty() && failed > 0 {
        db.set_meta(REINDEX_REQUIRED_META_KEY, "true")?;
        anyhow::bail!(
            "reindex embedded none of {failed} observation(s); kept the existing vectors and model"
        );
    }
    db.replace_all_vectors(vectors, model)?;
    if failed == 0 && db.list_observation_ids_missing_vectors()?.is_empty() {
        db.delete_meta(REINDEX_REQUIRED_META_KEY)?;
    } else {
        db.set_meta(REINDEX_REQUIRED_META_KEY, "true")?;
    }
    Ok(ReindexReport {
        embedded: vectors.len(),
        failed,
    })
}

fn build_search_text_for(
    title: &str,
    content: &str,
    concepts: Option<&[String]>,
    facts: Option<&[String]>,
) -> String {
    crate::embed::build_search_text(title, content, &as_strs(concepts), &as_strs(facts))
}

fn as_strs(items: Option<&[String]>) -> Vec<&str> {
    items
        .unwrap_or_default()
        .iter()
        .map(String::as_str)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORED_MODEL: &str = "AllMiniLML6V2";
    const NEW_MODEL: &str = "BGESmallENV15";

    fn db_with_one_vector() -> Database {
        let db = Database::open_in_memory().unwrap();
        db.set_meta("embedding_model", STORED_MODEL).unwrap();
        db.insert_vector(1, &vec![0.1; crate::embed::EMBEDDING_DIMENSION])
            .unwrap();
        db
    }

    #[test]
    fn should_keep_old_vectors_when_every_embedding_fails() {
        let db = db_with_one_vector();

        let result = commit_reindex(&db, &[], 3, NEW_MODEL);

        assert!(result.is_err());
        assert_eq!(db.count_vector_entries().unwrap(), 1);
        assert_eq!(
            db.get_meta("embedding_model").as_deref(),
            Some(STORED_MODEL)
        );
        assert_eq!(
            db.get_meta(REINDEX_REQUIRED_META_KEY).as_deref(),
            Some("true")
        );
    }

    #[test]
    fn should_swap_vectors_when_some_embeddings_succeed() {
        let db = db_with_one_vector();
        let vectors = vec![(2, vec![0.2; crate::embed::EMBEDDING_DIMENSION])];

        let report = commit_reindex(&db, &vectors, 1, NEW_MODEL).unwrap();

        assert_eq!(
            report,
            ReindexReport {
                embedded: 1,
                failed: 1
            }
        );
        assert_eq!(db.get_meta("embedding_model").as_deref(), Some(NEW_MODEL));
    }

    #[test]
    fn should_keep_reindex_flag_when_a_row_saved_during_reindex_has_no_vector() {
        let db = Database::open_in_memory().unwrap();
        let saved_during_reindex = db
            .insert_observation(&crate::db::NewObservation {
                project: "proj".into(),
                title: "late".into(),
                content: "saved while reindex ran".into(),
                obs_type: "discovery".into(),
                concepts: None,
                facts: None,
                files: None,
                topic_key: None,
                scope: "project".into(),
                session_id: None,
            })
            .unwrap();
        let vectors = vec![(
            saved_during_reindex + 1,
            vec![0.2; crate::embed::EMBEDDING_DIMENSION],
        )];

        commit_reindex(&db, &vectors, 0, NEW_MODEL).unwrap();

        assert_eq!(
            db.get_meta(REINDEX_REQUIRED_META_KEY).as_deref(),
            Some("true")
        );
    }
}

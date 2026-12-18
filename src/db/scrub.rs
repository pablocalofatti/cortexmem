use std::collections::HashSet;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};

use super::observations::{OBSERVATION_COLUMNS, compute_content_hash, map_observation_row};
use super::transfer::mark_for_git_sync_republish;
use super::{Database, Observation, Prompt};

const OBSERVATION_ENTITY: &str = "observation";
const UPSERT_OP: &str = "upsert";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextRow {
    pub id: i64,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct ObservationScrub {
    pub id: i64,
    pub topic_key: Option<String>,
    pub obs_type: String,
    pub scope: String,
    pub title: String,
    pub content: String,
    pub concepts: Option<Vec<String>>,
    pub facts: Option<Vec<String>>,
    pub files: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct ScrubPlan {
    pub observations: Vec<ObservationScrub>,
    pub prompts: Vec<TextRow>,
    pub feedback: Vec<TextRow>,
    pub sessions: Vec<TextRow>,
    pub session_directories: Vec<TextRow>,
    pub mutations: Vec<TextRow>,
}

impl ScrubPlan {
    pub fn is_empty(&self) -> bool {
        self.observations.is_empty()
            && self.prompts.is_empty()
            && self.feedback.is_empty()
            && self.sessions.is_empty()
            && self.session_directories.is_empty()
            && self.mutations.is_empty()
    }
}

fn projects_param(projects: Option<&[String]>) -> Result<Option<String>> {
    Ok(projects.map(serde_json::to_string).transpose()?)
}

fn ids_param(ids: &[i64]) -> Result<String> {
    Ok(serde_json::to_string(ids)?)
}

fn collect_text_rows(
    db: &Database,
    sql: &str,
    projects: Option<&[String]>,
) -> Result<Vec<TextRow>> {
    query_text_rows(db, sql, projects_param(projects)?)
}

fn query_text_rows(db: &Database, sql: &str, param: Option<String>) -> Result<Vec<TextRow>> {
    let mut stmt = db.conn().prepare(sql)?;
    let rows = stmt
        .query_map([param], |row| {
            Ok(TextRow {
                id: row.get(0)?,
                text: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Soft-deletes the older live rows whose topic key now collides with a scrubbed row. A retired
/// row the plan did not rewrite gets a revision bump too, so peers apply the tombstone as a
/// newer revision of their copy instead of keeping it live.
fn retire_collided_topic_keys(conn: &Connection, plan: &ScrubPlan) -> Result<HashSet<i64>> {
    let plan_ids: Vec<i64> = plan.observations.iter().map(|o| o.id).collect();
    let plan_ids = ids_param(&plan_ids)?;
    let mut stmt = conn.prepare(
        "UPDATE observations SET deleted_at = datetime('now'), updated_at = datetime('now'),
            revision_count = revision_count
                + (id NOT IN (SELECT value FROM json_each(?2)))
         WHERE deleted_at IS NULL
           AND topic_key = (SELECT topic_key FROM observations WHERE id = ?1)
           AND project = (SELECT project FROM observations WHERE id = ?1)
           AND EXISTS (
               SELECT 1 FROM observations AS newer
               WHERE newer.deleted_at IS NULL
                 AND newer.project = observations.project
                 AND newer.topic_key = observations.topic_key
                 AND (datetime(newer.updated_at) > datetime(observations.updated_at)
                      OR (datetime(newer.updated_at) = datetime(observations.updated_at)
                          AND newer.id > observations.id))
           )
         RETURNING id",
    )?;
    let mut retired = HashSet::new();
    for obs in plan.observations.iter().filter(|o| o.topic_key.is_some()) {
        let ids = stmt
            .query_map(rusqlite::params![obs.id, plan_ids], |row| row.get(0))?
            .collect::<Result<Vec<i64>, _>>()?;
        retired.extend(ids);
    }
    Ok(retired)
}

/// Cloud peers learn a scrubbed or retired row only from a new mutation: a row the cloud
/// already acknowledged gets an `upsert` with its scrubbed revision, and a retired row gets
/// one (its tombstone) whenever it was ever queued, since its unpushed payload says it is live.
fn queue_scrubbed_cloud_revisions(
    conn: &Connection,
    plan: &ScrubPlan,
    retired: &HashSet<i64>,
) -> Result<()> {
    let mut ids: Vec<i64> = plan.observations.iter().map(|o| o.id).collect();
    ids.extend(retired.iter().copied());
    ids.sort_unstable();
    ids.dedup();
    let sql = format!("SELECT {OBSERVATION_COLUMNS} FROM observations WHERE id = ?1");
    for id in ids {
        let acked_only = !retired.contains(&id);
        if !has_observation_mutation(conn, id, acked_only)? {
            continue;
        }
        let Some(current) = conn.query_row(&sql, [id], map_observation_row).optional()? else {
            continue;
        };
        conn.execute(
            "INSERT INTO sync_mutations (entity, entity_key, op, payload, project)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                OBSERVATION_ENTITY,
                id.to_string(),
                UPSERT_OP,
                serde_json::to_string(&current)?,
                current.project
            ],
        )?;
    }
    Ok(())
}

fn has_observation_mutation(conn: &Connection, id: i64, acked_only: bool) -> Result<bool> {
    let exists = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_mutations
             WHERE entity = ?1 AND entity_key = ?2 AND (NOT ?3 OR acked_at IS NOT NULL))",
        rusqlite::params![OBSERVATION_ENTITY, id.to_string(), acked_only],
        |row| row.get(0),
    )?;
    Ok(exists)
}

impl Database {
    pub fn list_observations_for_scrub(
        &self,
        projects: Option<&[String]>,
    ) -> Result<Vec<Observation>> {
        let sql = format!(
            "SELECT {OBSERVATION_COLUMNS} FROM observations
             WHERE (?1 IS NULL OR project IN (SELECT value FROM json_each(?1))) ORDER BY id"
        );
        let mut stmt = self.conn().prepare(&sql)?;
        let rows = stmt
            .query_map([projects_param(projects)?], map_observation_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_prompts_for_scrub(&self, projects: Option<&[String]>) -> Result<Vec<Prompt>> {
        let mut stmt = self.conn().prepare(
            "SELECT id, session_id, content, project, created_at
             FROM user_prompts WHERE (?1 IS NULL OR project IN (SELECT value FROM json_each(?1))) ORDER BY id",
        )?;
        let rows = stmt
            .query_map([projects_param(projects)?], super::prompts::map_prompt_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_feedback_for_scrub(&self, projects: Option<&[String]>) -> Result<Vec<TextRow>> {
        collect_text_rows(
            self,
            "SELECT f.id, f.query_text FROM search_feedback f
             LEFT JOIN observations o ON o.id = f.observation_id
             WHERE (?1 IS NULL OR o.project IN (SELECT value FROM json_each(?1))) ORDER BY f.id",
            projects,
        )
    }

    pub fn list_session_summaries_for_scrub(
        &self,
        projects: Option<&[String]>,
    ) -> Result<Vec<TextRow>> {
        collect_text_rows(
            self,
            "SELECT id, summary FROM sessions
             WHERE summary IS NOT NULL AND (?1 IS NULL OR project IN (SELECT value FROM json_each(?1))) ORDER BY id",
            projects,
        )
    }

    pub fn list_session_directories_for_scrub(
        &self,
        projects: Option<&[String]>,
    ) -> Result<Vec<TextRow>> {
        collect_text_rows(
            self,
            "SELECT id, directory FROM sessions
             WHERE (?1 IS NULL OR project IN (SELECT value FROM json_each(?1))) ORDER BY id",
            projects,
        )
    }

    pub fn list_mutation_payloads_for_scrub(
        &self,
        projects: Option<&[String]>,
    ) -> Result<Vec<TextRow>> {
        collect_text_rows(
            self,
            "SELECT seq, payload FROM sync_mutations
             WHERE (?1 IS NULL OR project IN (SELECT value FROM json_each(?1))) ORDER BY seq",
            projects,
        )
    }

    pub fn list_observations_by_ids_for_scrub(&self, ids: &[i64]) -> Result<Vec<Observation>> {
        let sql = format!(
            "SELECT {OBSERVATION_COLUMNS} FROM observations
             WHERE id IN (SELECT value FROM json_each(?1)) ORDER BY id"
        );
        let mut stmt = self.conn().prepare(&sql)?;
        let rows = stmt
            .query_map([ids_param(ids)?], map_observation_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_session_summaries_by_ids(&self, ids: &[i64]) -> Result<Vec<TextRow>> {
        query_text_rows(
            self,
            "SELECT id, summary FROM sessions
             WHERE summary IS NOT NULL AND id IN (SELECT value FROM json_each(?1)) ORDER BY id",
            Some(ids_param(ids)?),
        )
    }

    pub fn list_session_directories_by_ids(&self, ids: &[i64]) -> Result<Vec<TextRow>> {
        query_text_rows(
            self,
            "SELECT id, directory FROM sessions
             WHERE id IN (SELECT value FROM json_each(?1)) ORDER BY id",
            Some(ids_param(ids)?),
        )
    }

    /// Sync payloads recorded for the given observations (entity_key holds the id as text).
    pub fn list_mutation_payloads_for_observations(&self, ids: &[i64]) -> Result<Vec<TextRow>> {
        let keys: Vec<String> = ids.iter().map(i64::to_string).collect();
        query_text_rows(
            self,
            "SELECT seq, payload FROM sync_mutations
             WHERE entity = 'observation' AND entity_key IN (SELECT value FROM json_each(?1))
             ORDER BY seq",
            Some(serde_json::to_string(&keys)?),
        )
    }

    pub fn apply_scrub_plan(&self, plan: &ScrubPlan) -> Result<()> {
        self.conn().pragma_update(None, "secure_delete", "ON")?;
        let tx = self.immediate_transaction()?;

        for obs in &plan.observations {
            tx.execute(
                "UPDATE observations SET title = ?1, content = ?2, concepts = ?3, facts = ?4,
                    files = ?5, content_hash = ?6, topic_key = ?8, type = ?9, scope = ?10,
                    revision_count = revision_count + 1, updated_at = datetime('now')
                 WHERE id = ?7",
                rusqlite::params![
                    obs.title,
                    obs.content,
                    obs.concepts
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?,
                    obs.facts.as_ref().map(serde_json::to_string).transpose()?,
                    obs.files.as_ref().map(serde_json::to_string).transpose()?,
                    compute_content_hash(&obs.content),
                    obs.id,
                    obs.topic_key,
                    obs.obs_type,
                    obs.scope,
                ],
            )?;
            tx.execute("DELETE FROM vec_observations WHERE rowid = ?1", [obs.id])?;
        }

        let retired = retire_collided_topic_keys(&tx, plan)?;
        mark_for_git_sync_republish(&tx, &retired)?;
        queue_scrubbed_cloud_revisions(&tx, plan, &retired)?;

        if !plan.observations.is_empty() {
            tx.execute(
                "INSERT INTO observations_fts(observations_fts) VALUES('rebuild')",
                [],
            )?;
            tx.execute(
                "INSERT INTO observations_fts(observations_fts, rowid, title, content, concepts, facts, type, project)
                 SELECT 'delete', id, title, content, COALESCE(concepts, ''), COALESCE(facts, ''), type, project
                 FROM observations WHERE deleted_at IS NOT NULL",
                [],
            )?;
        }

        for prompt in &plan.prompts {
            tx.execute("DELETE FROM prompts_fts WHERE rowid = ?1", [prompt.id])?;
            tx.execute(
                "UPDATE user_prompts SET content = ?1 WHERE id = ?2",
                rusqlite::params![prompt.text, prompt.id],
            )?;
            tx.execute(
                "INSERT INTO prompts_fts(rowid, content, project)
                 SELECT id, content, COALESCE(project, '') FROM user_prompts WHERE id = ?1",
                [prompt.id],
            )?;
        }

        for row in &plan.feedback {
            tx.execute(
                "UPDATE search_feedback SET query_text = ?1 WHERE id = ?2",
                rusqlite::params![row.text, row.id],
            )?;
        }

        for row in &plan.sessions {
            tx.execute(
                "UPDATE sessions SET summary = ?1 WHERE id = ?2",
                rusqlite::params![row.text, row.id],
            )?;
        }

        for row in &plan.session_directories {
            tx.execute(
                "UPDATE sessions SET directory = ?1 WHERE id = ?2",
                rusqlite::params![row.text, row.id],
            )?;
        }

        for row in &plan.mutations {
            tx.execute(
                "UPDATE sync_mutations SET payload = ?1 WHERE seq = ?2",
                rusqlite::params![row.text, row.id],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    fn checkpoint_truncate(&self) -> Result<bool> {
        let busy: i64 = self
            .conn()
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
        Ok(busy == 0)
    }

    /// Checkpoint and truncate the WAL, then VACUUM and checkpoint again so text overwritten by
    /// a scrub is gone from the WAL and from free pages. Returns `false` when another connection
    /// kept the WAL from being fully checkpointed.
    pub fn purge_freed_pages(&self) -> Result<bool> {
        let before = self.checkpoint_truncate()?;
        self.conn().execute_batch("VACUUM;")?;
        let after = self.checkpoint_truncate()?;
        Ok(before && after)
    }
}

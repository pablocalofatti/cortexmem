use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::Database;

const SQLITE_DATETIME_LEN: usize = 19;
const RFC3339_DATE_TIME_SEPARATOR: &str = "T";
const SQLITE_DATE_TIME_SEPARATOR: &str = " ";

#[derive(Debug, Clone)]
pub struct NewObservation {
    pub project: String,
    pub title: String,
    pub content: String,
    pub obs_type: String,
    pub concepts: Option<Vec<String>>,
    pub facts: Option<Vec<String>>,
    pub files: Option<Vec<String>>,
    pub topic_key: Option<String>,
    pub scope: String,
    pub session_id: Option<i64>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ExportFilter<'a> {
    pub projects: &'a [String],
    pub types: &'a [String],
    pub exclude_ids: &'a [i64],
    pub since_id: Option<i64>,
    pub until_id: Option<i64>,
    pub since: Option<&'a str>,
    pub scope: Option<&'a str>,
    pub topic_prefix: Option<&'a str>,
    pub include_deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Observation {
    pub id: i64,
    pub session_id: Option<i64>,
    pub project: String,
    pub topic_key: Option<String>,
    #[serde(rename = "type")]
    pub obs_type: String,
    pub title: String,
    pub content: String,
    pub concepts: Option<Vec<String>>,
    pub facts: Option<Vec<String>>,
    pub files: Option<Vec<String>>,
    pub scope: String,
    pub tier: String,
    pub access_count: i64,
    pub revision_count: i64,
    pub content_hash: String,
    pub created_at: String,
    pub updated_at: String,
    pub deleted_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_id: Option<String>,
    /// When the row was last read; local only, never exported or synced.
    #[serde(skip)]
    pub last_accessed_at: Option<String>,
}

impl Observation {
    /// The later of the last content edit and the last read, for decay and search recency.
    pub fn last_activity_at(&self) -> &str {
        match self.last_accessed_at.as_deref() {
            Some(accessed) if sortable_datetime(accessed) > sortable_datetime(&self.updated_at) => {
                accessed
            }
            _ => &self.updated_at,
        }
    }
}

/// `2026-03-09T12:00:00Z` (v1.4.0 rows) and `2026-03-09 12:00:00` (SQLite) in one comparable form.
fn sortable_datetime(value: &str) -> String {
    value.get(..SQLITE_DATETIME_LEN).unwrap_or(value).replacen(
        RFC3339_DATE_TIME_SEPARATOR,
        SQLITE_DATE_TIME_SEPARATOR,
        1,
    )
}

pub(crate) fn compute_content_hash(content: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    format!("{:x}", hasher.finalize())
}

pub(super) fn vec_to_json(v: &Option<Vec<String>>) -> Option<String> {
    v.as_ref()
        .map(|items| serde_json::to_string(items).unwrap_or_default())
}

fn json_to_vec(s: &Option<String>) -> Option<Vec<String>> {
    s.as_ref().and_then(|json| serde_json::from_str(json).ok())
}

pub(super) const OBSERVATION_COLUMNS: &str =
    "id, session_id, project, topic_key, type, title, content,
    concepts, facts, files, scope, tier, access_count,
    revision_count, content_hash, created_at, updated_at, deleted_at,
    COALESCE(origin_id, content_hash) AS origin_id, last_accessed_at";

pub(super) fn map_observation_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Observation> {
    let concepts_json: Option<String> = row.get(7)?;
    let facts_json: Option<String> = row.get(8)?;
    let files_json: Option<String> = row.get(9)?;

    Ok(Observation {
        id: row.get(0)?,
        session_id: row.get(1)?,
        project: row.get(2)?,
        topic_key: row.get(3)?,
        obs_type: row.get(4)?,
        title: row.get(5)?,
        content: row.get(6)?,
        concepts: json_to_vec(&concepts_json),
        facts: json_to_vec(&facts_json),
        files: json_to_vec(&files_json),
        scope: row.get(10)?,
        tier: row.get(11)?,
        access_count: row.get(12)?,
        revision_count: row.get(13)?,
        content_hash: row.get(14)?,
        created_at: row.get(15)?,
        updated_at: row.get(16)?,
        deleted_at: row.get(17)?,
        origin_id: row.get(18)?,
        last_accessed_at: row.get(19)?,
    })
}

impl Database {
    pub fn insert_observation(&self, obs: &NewObservation) -> Result<i64> {
        let hash = compute_content_hash(&obs.content);
        let concepts_json = vec_to_json(&obs.concepts);
        let facts_json = vec_to_json(&obs.facts);
        let files_json = vec_to_json(&obs.files);

        self.conn().execute(
            "INSERT INTO observations (session_id, project, topic_key, type, title, content,
             concepts, facts, files, scope, content_hash, origin_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            rusqlite::params![
                obs.session_id,
                obs.project,
                obs.topic_key,
                obs.obs_type,
                obs.title,
                obs.content,
                concepts_json,
                facts_json,
                files_json,
                obs.scope,
                hash,
                uuid::Uuid::new_v4().to_string(),
            ],
        )?;

        Ok(self.conn().last_insert_rowid())
    }

    pub fn get_observation(&self, id: i64) -> Result<Option<Observation>> {
        let sql = format!("SELECT {OBSERVATION_COLUMNS} FROM observations WHERE id = ?1");
        let result = self.conn().query_row(&sql, [id], map_observation_row);

        match result {
            Ok(obs) => Ok(Some(obs)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn find_by_topic_key(&self, project: &str, topic_key: &str) -> Result<Option<Observation>> {
        let result = self.conn().query_row(
            "SELECT id FROM observations
             WHERE project = ?1 AND topic_key = ?2 AND deleted_at IS NULL
             ORDER BY updated_at DESC LIMIT 1",
            rusqlite::params![project, topic_key],
            |row| row.get::<_, i64>(0),
        );

        match result {
            Ok(id) => self.get_observation(id),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn find_by_content_hash(
        &self,
        hash: &str,
        within_minutes: i64,
    ) -> Result<Option<Observation>> {
        let result = self.conn().query_row(
            "SELECT id FROM observations
             WHERE content_hash = ?1
               AND deleted_at IS NULL
               AND datetime(created_at) >= datetime('now', ?2)
             ORDER BY created_at DESC LIMIT 1",
            rusqlite::params![hash, format!("-{within_minutes} minutes")],
            |row| row.get::<_, i64>(0),
        );

        match result {
            Ok(id) => self.get_observation(id),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn upsert_observation(&self, obs: &NewObservation) -> Result<i64> {
        if let Some(ref topic_key) = obs.topic_key
            && let Some(existing) = self.find_by_topic_key(&obs.project, topic_key)?
        {
            let hash = compute_content_hash(&obs.content);
            let concepts_json = vec_to_json(&obs.concepts);
            let facts_json = vec_to_json(&obs.facts);
            let files_json = vec_to_json(&obs.files);

            self.conn().execute(
                "UPDATE observations SET
                    title = ?1, content = ?2, concepts = ?3, facts = ?4,
                    files = ?5, content_hash = ?6,
                    revision_count = revision_count + 1,
                    updated_at = datetime('now')
                 WHERE id = ?7",
                rusqlite::params![
                    obs.title,
                    obs.content,
                    concepts_json,
                    facts_json,
                    files_json,
                    hash,
                    existing.id,
                ],
            )?;

            return Ok(existing.id);
        }

        self.insert_observation(obs)
    }

    pub fn soft_delete(&self, id: i64) -> Result<()> {
        self.conn().execute(
            "UPDATE observations SET deleted_at = datetime('now') WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }

    pub fn hard_delete(&self, id: i64) -> Result<()> {
        self.conn()
            .execute("DELETE FROM observations WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn increment_access_count(&self, id: i64) -> Result<()> {
        self.conn().execute(
            "UPDATE observations SET access_count = access_count + 1, last_accessed_at = datetime('now') WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }

    pub fn list_observations(&self, project: &str, limit: i64) -> Result<Vec<Observation>> {
        let mut stmt = self.conn().prepare(
            "SELECT id FROM observations
             WHERE project = ?1 AND deleted_at IS NULL
             ORDER BY updated_at DESC LIMIT ?2",
        )?;

        let ids: Vec<i64> = stmt
            .query_map(rusqlite::params![project, limit], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;

        let mut observations = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(obs) = self.get_observation(id)? {
                observations.push(obs);
            }
        }

        Ok(observations)
    }

    pub fn list_all_active_observations(&self) -> Result<Vec<Observation>> {
        let mut stmt = self.conn().prepare(
            "SELECT id FROM observations WHERE deleted_at IS NULL ORDER BY updated_at DESC",
        )?;

        let ids: Vec<i64> = stmt
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;

        let mut observations = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(obs) = self.get_observation(id)? {
                observations.push(obs);
            }
        }

        Ok(observations)
    }

    pub fn update_observation_fields(
        &self,
        id: i64,
        title: Option<&str>,
        content: Option<&str>,
        concepts: Option<&Vec<String>>,
        facts: Option<&Vec<String>>,
        files: Option<&Vec<String>>,
    ) -> Result<()> {
        let mut sets = Vec::new();
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();

        if let Some(t) = title {
            sets.push("title = ?");
            params.push(Box::new(t.to_string()));
        }
        if let Some(c) = content {
            let hash = compute_content_hash(c);
            sets.push("content = ?");
            params.push(Box::new(c.to_string()));
            sets.push("content_hash = ?");
            params.push(Box::new(hash));
        }
        if let Some(c) = concepts {
            sets.push("concepts = ?");
            params.push(Box::new(serde_json::to_string(c).unwrap_or_default()));
        }
        if let Some(f) = facts {
            sets.push("facts = ?");
            params.push(Box::new(serde_json::to_string(f).unwrap_or_default()));
        }
        if let Some(f) = files {
            sets.push("files = ?");
            params.push(Box::new(serde_json::to_string(f).unwrap_or_default()));
        }

        if sets.is_empty() {
            return Ok(());
        }

        sets.push("revision_count = revision_count + 1");
        sets.push("updated_at = datetime('now')");

        let sql = format!("UPDATE observations SET {} WHERE id = ?", sets.join(", "));
        params.push(Box::new(id));

        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params.iter().map(|p| p.as_ref()).collect();
        self.conn().execute(&sql, param_refs.as_slice())?;

        Ok(())
    }

    pub fn get_timeline(
        &self,
        project: &str,
        target_id: i64,
        window: i64,
    ) -> Result<Vec<Observation>> {
        // Get observations around the target, ordered by created_at
        let mut stmt = self.conn().prepare(
            "SELECT id FROM observations
             WHERE project = ?1 AND deleted_at IS NULL
             ORDER BY created_at ASC",
        )?;

        let all_ids: Vec<i64> = stmt
            .query_map(rusqlite::params![project], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;

        // Find the position of target_id
        let pos = all_ids.iter().position(|&id| id == target_id);
        let Some(pos) = pos else {
            return Ok(vec![]);
        };

        let start = pos.saturating_sub(window as usize);
        let end = (pos + window as usize + 1).min(all_ids.len());
        let window_ids = &all_ids[start..end];

        let mut observations = Vec::with_capacity(window_ids.len());
        for &id in window_ids {
            if let Some(obs) = self.get_observation(id)? {
                observations.push(obs);
            }
        }

        Ok(observations)
    }

    pub fn list_topic_keys(&self, project: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn().prepare(
            "SELECT DISTINCT topic_key FROM observations
             WHERE project = ?1 AND topic_key IS NOT NULL AND deleted_at IS NULL
             ORDER BY topic_key",
        )?;

        let keys: Vec<String> = stmt
            .query_map(rusqlite::params![project], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(keys)
    }

    pub fn update_tier(&self, id: i64, tier: &str) -> Result<()> {
        self.conn().execute(
            "UPDATE observations SET tier = ?2 WHERE id = ?1",
            rusqlite::params![id, tier],
        )?;
        Ok(())
    }

    pub fn count_by_tier(&self, project: Option<&str>) -> Result<Vec<(String, i64)>> {
        let (sql, params): (&str, Vec<Box<dyn rusqlite::types::ToSql>>) = match project {
            Some(p) => (
                "SELECT tier, COUNT(*) FROM observations WHERE deleted_at IS NULL AND project = ?1 GROUP BY tier ORDER BY tier",
                vec![Box::new(p.to_string())],
            ),
            None => (
                "SELECT tier, COUNT(*) FROM observations WHERE deleted_at IS NULL GROUP BY tier ORDER BY tier",
                vec![],
            ),
        };

        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params.iter().map(|p| p.as_ref()).collect();
        let mut stmt = self.conn().prepare(sql)?;
        let rows = stmt
            .query_map(param_refs.as_slice(), |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn count_by_type(&self, project: Option<&str>) -> Result<Vec<(String, i64)>> {
        let (sql, params): (&str, Vec<Box<dyn rusqlite::types::ToSql>>) = match project {
            Some(p) => (
                "SELECT type, COUNT(*) FROM observations WHERE deleted_at IS NULL AND project = ?1 GROUP BY type ORDER BY type",
                vec![Box::new(p.to_string())],
            ),
            None => (
                "SELECT type, COUNT(*) FROM observations WHERE deleted_at IS NULL GROUP BY type ORDER BY type",
                vec![],
            ),
        };

        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params.iter().map(|p| p.as_ref()).collect();
        let mut stmt = self.conn().prepare(sql)?;
        let rows = stmt
            .query_map(param_refs.as_slice(), |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn count_active(&self, project: Option<&str>) -> Result<usize> {
        let (sql, params): (&str, Vec<Box<dyn rusqlite::types::ToSql>>) = match project {
            Some(p) => (
                "SELECT COUNT(*) FROM observations WHERE deleted_at IS NULL AND project = ?1",
                vec![Box::new(p.to_string())],
            ),
            None => (
                "SELECT COUNT(*) FROM observations WHERE deleted_at IS NULL",
                vec![],
            ),
        };

        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            params.iter().map(|p| p.as_ref()).collect();
        let count: i64 = self
            .conn()
            .query_row(sql, param_refs.as_slice(), |row| row.get(0))?;
        Ok(count as usize)
    }

    pub fn list_all_observations_for_export(
        &self,
        project: Option<&str>,
        include_deleted: bool,
    ) -> Result<Vec<Observation>> {
        let mut stmt = self.conn().prepare(
            "SELECT id FROM observations
             WHERE (?1 IS NULL OR project = ?1) AND (?2 OR deleted_at IS NULL)
             ORDER BY id",
        )?;
        let ids: Vec<i64> = stmt
            .query_map(rusqlite::params![project, include_deleted], |row| {
                row.get(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut observations = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(obs) = self.get_observation(id)? {
                observations.push(obs);
            }
        }
        Ok(observations)
    }

    pub fn list_filtered_observations_for_export(
        &self,
        filter: &ExportFilter<'_>,
    ) -> Result<Vec<Observation>> {
        let mut stmt = self.conn().prepare(
            "SELECT id FROM observations
             WHERE (?1 OR deleted_at IS NULL)
               AND (json_array_length(?2) = 0 OR project IN (SELECT value FROM json_each(?2)))
               AND (json_array_length(?3) = 0 OR type IN (SELECT value FROM json_each(?3)))
               AND id NOT IN (SELECT value FROM json_each(?4))
               AND (?5 IS NULL OR id > ?5)
               AND (?6 IS NULL OR datetime(updated_at) >= datetime(?6))
               AND (?7 IS NULL OR scope = ?7)
               AND (?8 IS NULL OR substr(topic_key, 1, length(?8)) = ?8)
               AND (?9 IS NULL OR id <= ?9)
             ORDER BY id",
        )?;
        let ids: Vec<i64> = stmt
            .query_map(
                rusqlite::params![
                    filter.include_deleted,
                    serde_json::to_string(filter.projects)?,
                    serde_json::to_string(filter.types)?,
                    serde_json::to_string(filter.exclude_ids)?,
                    filter.since_id,
                    filter.since,
                    filter.scope,
                    filter.topic_prefix,
                    filter.until_id,
                ],
                |row| row.get(0),
            )?
            .collect::<Result<Vec<_>, _>>()?;

        let mut observations = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(obs) = self.get_observation(id)? {
                observations.push(obs);
            }
        }
        Ok(observations)
    }

    pub fn max_observation_id(&self) -> Result<Option<i64>> {
        let max = self
            .conn()
            .query_row("SELECT MAX(id) FROM observations", [], |row| row.get(0))?;
        Ok(max)
    }

    pub fn list_observations_without_concepts(&self) -> Result<Vec<i64>> {
        let mut stmt = self.conn().prepare(
            "SELECT id FROM observations WHERE deleted_at IS NULL AND (concepts IS NULL OR concepts = '[]')",
        )?;
        let ids = stmt
            .query_map([], |row| row.get(0))?
            .collect::<std::result::Result<Vec<i64>, _>>()?;
        Ok(ids)
    }

    pub fn backdate_observation(&self, id: i64, days_ago: i64) -> Result<()> {
        let offset = format!("-{days_ago} days");
        self.conn().execute(
            "UPDATE observations SET created_at = datetime('now', ?2), updated_at = datetime('now', ?2) WHERE id = ?1",
            rusqlite::params![id, offset],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_prefer_a_later_read_over_an_rfc3339_edit_time_on_the_same_day() {
        let db = Database::open_in_memory().unwrap();
        let id = db
            .insert_observation(&NewObservation {
                project: "proj".into(),
                title: "t".into(),
                content: "c".into(),
                obs_type: "decision".into(),
                concepts: None,
                facts: None,
                files: None,
                topic_key: None,
                scope: "project".into(),
                session_id: None,
            })
            .unwrap();
        let mut obs = db.get_observation(id).unwrap().unwrap();
        obs.updated_at = "2026-03-09T12:00:00Z".into();
        obs.last_accessed_at = Some("2026-03-09 18:00:00".into());

        assert_eq!(obs.last_activity_at(), "2026-03-09 18:00:00");
    }

    #[test]
    fn should_expose_content_hash_as_origin_id_for_rows_written_without_one() {
        let db = Database::open_in_memory().unwrap();
        let id = db
            .insert_observation(&NewObservation {
                project: "proj".into(),
                title: "t".into(),
                content: "legacy row".into(),
                obs_type: "note".into(),
                concepts: None,
                facts: None,
                files: None,
                topic_key: None,
                scope: "project".into(),
                session_id: None,
            })
            .unwrap();
        db.conn()
            .execute(
                "UPDATE observations SET origin_id = NULL WHERE id = ?1",
                [id],
            )
            .unwrap();

        let stored = db.get_observation(id).unwrap().unwrap();

        assert_eq!(
            stored.origin_id.as_deref(),
            Some(stored.content_hash.as_str())
        );
    }
}

use anyhow::{Result, bail};
use rusqlite::Connection;

use super::Database;
use super::sync::GIT_SYNC_STATE_PREFIX;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSummary {
    pub name: String,
    pub observations: i64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectMergeOutcome {
    pub observations: usize,
    pub sessions: usize,
    pub prompts: usize,
    pub topic_key_conflicts: usize,
}

impl Database {
    pub fn list_projects(&self) -> Result<Vec<ProjectSummary>> {
        let mut stmt = self.conn().prepare(
            "SELECT name, SUM(obs), SUM(sess) FROM (
                 SELECT project AS name,
                        CASE WHEN deleted_at IS NULL THEN 1 ELSE 0 END AS obs,
                        0 AS sess
                 FROM observations
                 UNION ALL
                 SELECT project, 0, 1 FROM sessions
                 UNION ALL
                 SELECT project, 0, 0 FROM user_prompts WHERE project IS NOT NULL
             )
             GROUP BY name ORDER BY name",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(ProjectSummary {
                    name: row.get(0)?,
                    observations: row.get(1)?,
                    sessions: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn merge_project(&self, from: &str, to: &str) -> Result<ProjectMergeOutcome> {
        self.run_project_merge(from, to, true)
    }

    /// Count what `merge_project` would change, then roll the transaction back.
    pub fn preview_project_merge(&self, from: &str, to: &str) -> Result<ProjectMergeOutcome> {
        self.run_project_merge(from, to, false)
    }

    fn run_project_merge(&self, from: &str, to: &str, commit: bool) -> Result<ProjectMergeOutcome> {
        if from.trim().is_empty() || to.trim().is_empty() {
            bail!("project names must not be empty");
        }
        if from == to {
            bail!("cannot merge project '{from}' into itself");
        }

        let tx = self.immediate_transaction()?;
        let topic_key_conflicts = retire_shadowed_topic_keys(&tx, from, to)?;
        let outcome = ProjectMergeOutcome {
            observations: tx.execute(
                "UPDATE observations SET project = ?2 WHERE project = ?1",
                [from, to],
            )?,
            sessions: tx.execute(
                "UPDATE sessions SET project = ?2 WHERE project = ?1",
                [from, to],
            )?,
            prompts: merge_prompts(&tx, from, to)?,
            topic_key_conflicts,
        };
        if !commit {
            return Ok(outcome);
        }
        if outcome.observations > 0 {
            rebuild_observation_fts(&tx)?;
        }
        tx.execute(
            "DELETE FROM sync_state WHERE target_key = ?1 || ?2",
            [GIT_SYNC_STATE_PREFIX, to],
        )?;
        tx.commit()?;
        Ok(outcome)
    }
}

fn retire_shadowed_topic_keys(conn: &Connection, from: &str, to: &str) -> Result<usize> {
    let retired = conn.execute(
        "UPDATE observations SET deleted_at = datetime('now')
         WHERE deleted_at IS NULL
           AND project IN (?1, ?2)
           AND topic_key IN (
               SELECT topic_key FROM observations
               WHERE project = ?1 AND deleted_at IS NULL AND topic_key IS NOT NULL
               INTERSECT
               SELECT topic_key FROM observations
               WHERE project = ?2 AND deleted_at IS NULL AND topic_key IS NOT NULL
           )
           AND EXISTS (
               SELECT 1 FROM observations AS newer
               WHERE newer.deleted_at IS NULL
                 AND newer.project IN (?1, ?2)
                 AND newer.topic_key = observations.topic_key
                 AND (datetime(newer.updated_at) > datetime(observations.updated_at)
                      OR (datetime(newer.updated_at) = datetime(observations.updated_at)
                          AND newer.id > observations.id))
           )",
        [from, to],
    )?;
    Ok(retired)
}

fn merge_prompts(conn: &Connection, from: &str, to: &str) -> Result<usize> {
    conn.execute(
        "UPDATE prompts_fts SET project = ?2
         WHERE rowid IN (SELECT id FROM user_prompts WHERE project = ?1)",
        [from, to],
    )?;
    let moved = conn.execute(
        "UPDATE user_prompts SET project = ?2 WHERE project = ?1",
        [from, to],
    )?;
    Ok(moved)
}

fn rebuild_observation_fts(conn: &Connection) -> Result<()> {
    conn.execute_batch("INSERT INTO observations_fts(observations_fts) VALUES('rebuild');")?;
    conn.execute(
        "INSERT INTO observations_fts(observations_fts, rowid, title, content, concepts, facts, type, project)
         SELECT 'delete', id, title, content, concepts, facts, type, project
         FROM observations WHERE deleted_at IS NOT NULL",
        [],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert_topic_row(db: &Database, project: &str, content: &str, updated_at: &str) {
        db.conn()
            .execute(
                "INSERT INTO observations (project, topic_key, type, title, content, content_hash, updated_at)
                 VALUES (?1, 'arch/auth', 'decision', 'auth', ?2, ?2, ?3)",
                [project, content, updated_at],
            )
            .unwrap();
    }

    #[test]
    fn should_keep_newer_topic_row_when_older_one_has_rfc3339_timestamp() {
        let db = Database::open_in_memory().unwrap();
        insert_topic_row(&db, "wt", "older", "2026-12-01T10:00:00Z");
        insert_topic_row(&db, "proj", "newer", "2026-12-01 11:00:00");

        db.merge_project("wt", "proj").unwrap();

        let live: String = db
            .conn()
            .query_row(
                "SELECT content FROM observations WHERE deleted_at IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(live, "newer");
    }
}

// Sync DB methods are currently used by integration tests and will be
// wired into the mutation capture layer (Task 2) and sync engine (Task 6).
#![allow(dead_code)]

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::{Database, Observation};

pub const GIT_SYNC_STATE_PREFIX: &str = "git:";
pub(crate) const REVISIONS_INDEXED_META_PREFIX: &str = "git_sync_revisions_indexed:";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncMutation {
    pub seq: i64,
    pub entity: String,
    pub entity_key: String,
    pub op: String,
    pub payload: String,
    pub project: String,
    pub occurred_at: String,
    pub acked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncState {
    pub target_key: String,
    pub last_pushed_seq: i64,
    pub last_pulled_seq: i64,
    pub last_error: Option<String>,
    pub updated_at: String,
}

pub const NEVER_SYNCED_AS_OF: &str = "1970-01-01 00:00:00";

/// A row queued for git-sync republishing; `seq` grows every time the row is queued again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GitSyncPending {
    pub observation_id: i64,
    pub seq: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncCheckpoint {
    pub cursor: i64,
    pub as_of: String,
}

impl From<&SyncState> for SyncCheckpoint {
    fn from(state: &SyncState) -> Self {
        Self {
            cursor: state.last_pushed_seq,
            as_of: state.updated_at.clone(),
        }
    }
}

impl Database {
    pub fn insert_sync_mutation(
        &self,
        entity: &str,
        entity_key: &str,
        op: &str,
        payload: &str,
        project: &str,
    ) -> Result<i64> {
        self.conn().execute(
            "INSERT INTO sync_mutations (entity, entity_key, op, payload, project)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![entity, entity_key, op, payload, project],
        )?;
        Ok(self.conn().last_insert_rowid())
    }

    pub fn list_unacked_mutations(&self, limit: i64) -> Result<Vec<SyncMutation>> {
        let mut stmt = self.conn().prepare(
            "SELECT seq, entity, entity_key, op, payload, project, occurred_at, acked_at
             FROM sync_mutations
             WHERE acked_at IS NULL
             ORDER BY seq ASC
             LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![limit], row_to_sync_mutation)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Whether the cloud already acknowledged a mutation of this observation.
    pub fn ack_mutations(&self, up_to_seq: i64) -> Result<()> {
        self.conn().execute(
            "UPDATE sync_mutations SET acked_at = datetime('now')
             WHERE seq <= ?1 AND acked_at IS NULL",
            rusqlite::params![up_to_seq],
        )?;
        Ok(())
    }

    pub fn update_sync_state(
        &self,
        target_key: &str,
        last_pushed_seq: i64,
        last_pulled_seq: i64,
        last_error: Option<&str>,
    ) -> Result<()> {
        self.conn().execute(
            "INSERT INTO sync_state (target_key, last_pushed_seq, last_pulled_seq, last_error, updated_at)
             VALUES (?1, ?2, ?3, ?4, datetime('now'))
             ON CONFLICT(target_key) DO UPDATE SET
                last_pushed_seq = excluded.last_pushed_seq,
                last_pulled_seq = excluded.last_pulled_seq,
                last_error = excluded.last_error,
                updated_at = excluded.updated_at",
            rusqlite::params![target_key, last_pushed_seq, last_pulled_seq, last_error],
        )?;
        Ok(())
    }

    pub fn get_sync_state(&self, target_key: &str) -> Result<Option<SyncState>> {
        let result = self.conn().query_row(
            "SELECT target_key, last_pushed_seq, last_pulled_seq, last_error, updated_at
             FROM sync_state WHERE target_key = ?1",
            rusqlite::params![target_key],
            row_to_sync_state,
        );

        match result {
            Ok(s) => Ok(Some(s)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn current_sync_checkpoint(&self, project: &str) -> Result<SyncCheckpoint> {
        let checkpoint = self.conn().query_row(
            "SELECT COALESCE(MAX(id), 0), datetime('now') FROM observations WHERE project = ?1",
            [project],
            |row| {
                Ok(SyncCheckpoint {
                    cursor: row.get(0)?,
                    as_of: row.get(1)?,
                })
            },
        )?;
        Ok(checkpoint)
    }

    pub fn record_sync_checkpoint(
        &self,
        target_key: &str,
        checkpoint: &SyncCheckpoint,
    ) -> Result<()> {
        self.conn().execute(
            "INSERT INTO sync_state (target_key, last_pushed_seq, last_pulled_seq, last_error, updated_at)
             VALUES (?1, ?2, 0, NULL, ?3)
             ON CONFLICT(target_key) DO UPDATE SET
                last_pushed_seq = excluded.last_pushed_seq,
                last_error = NULL,
                updated_at = excluded.updated_at",
            rusqlite::params![target_key, checkpoint.cursor, checkpoint.as_of],
        )?;
        Ok(())
    }

    /// Record a failed sync cycle without moving the checkpoint: an existing row keeps its cursor
    /// and `as_of`, and a target that never synced gets cursor 0 at [`NEVER_SYNCED_AS_OF`], which
    /// still selects every row on the next cycle.
    pub fn record_sync_error(&self, target_key: &str, error: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO sync_state (target_key, last_pushed_seq, last_pulled_seq, last_error, updated_at)
             VALUES (?1, 0, 0, ?2, ?3)
             ON CONFLICT(target_key) DO UPDATE SET last_error = excluded.last_error",
            rusqlite::params![target_key, error, NEVER_SYNCED_AS_OF],
        )?;
        Ok(())
    }

    /// Live rows changed since `since`, plus rows queued in `git_sync_pending` even when they
    /// are deleted: a scrub queues the rows it retired so peers receive the tombstone.
    pub fn list_observations_changed_since(
        &self,
        project: &str,
        since: Option<&SyncCheckpoint>,
    ) -> Result<Vec<Observation>> {
        let mut stmt = self.conn().prepare(
            "SELECT id FROM observations
             WHERE project = ?1
               AND ((deleted_at IS NULL
                     AND (?2 IS NULL OR id > ?2 OR datetime(updated_at) >= datetime(?3)))
                    OR id IN (SELECT observation_id FROM git_sync_pending))
             ORDER BY id",
        )?;
        let ids: Vec<i64> = stmt
            .query_map(
                rusqlite::params![
                    project,
                    since.map(|c| c.cursor),
                    since.map(|c| c.as_of.as_str())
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

    /// `project` rows queued for git-sync because an import updated them in place.
    pub fn list_git_sync_pending(&self, project: &str) -> Result<Vec<GitSyncPending>> {
        let mut stmt = self.conn().prepare(
            "SELECT p.observation_id, p.seq FROM git_sync_pending p
             JOIN observations o ON o.id = p.observation_id
             WHERE o.project = ?1 ORDER BY p.observation_id",
        )?;
        let pending = stmt
            .query_map([project], |row| {
                Ok(GitSyncPending {
                    observation_id: row.get(0)?,
                    seq: row.get(1)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(pending)
    }

    /// Removes the listed entries unless an import queued the row again since they were listed.
    pub fn clear_git_sync_pending(&self, listed: &[GitSyncPending]) -> Result<()> {
        let pairs: Vec<[i64; 2]> = listed.iter().map(|p| [p.observation_id, p.seq]).collect();
        self.conn().execute(
            "DELETE FROM git_sync_pending
             WHERE EXISTS (
                     SELECT 1 FROM json_each(?1) j
                     WHERE json_extract(j.value, '$[0]') = git_sync_pending.observation_id
                       AND git_sync_pending.seq <= json_extract(j.value, '$[1]'))
                OR observation_id NOT IN (SELECT id FROM observations)",
            [serde_json::to_string(&pairs)?],
        )?;
        Ok(())
    }

    pub fn has_sync_chunk(&self, chunk_id: &str) -> Result<bool> {
        let exists = self.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_chunks WHERE chunk_id = ?1)",
            [chunk_id],
            |row| row.get(0),
        )?;
        Ok(exists)
    }

    pub fn has_published_revision(&self, fingerprint: &str) -> Result<bool> {
        let exists = self.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_published_revisions WHERE fingerprint = ?1)",
            [fingerprint],
            |row| row.get(0),
        )?;
        Ok(exists)
    }

    pub fn record_published_revisions(&self, fingerprints: &[String]) -> Result<()> {
        let tx = self.immediate_transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT OR IGNORE INTO sync_published_revisions (fingerprint) VALUES (?1)",
            )?;
            for fingerprint in fingerprints {
                stmt.execute([fingerprint])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn revisions_indexed(&self, project: &str) -> bool {
        self.get_meta(&format!("{REVISIONS_INDEXED_META_PREFIX}{project}"))
            .is_some()
    }

    pub fn mark_revisions_indexed(&self, project: &str) -> Result<()> {
        self.set_meta(&format!("{REVISIONS_INDEXED_META_PREFIX}{project}"), "1")
    }

    pub fn record_sync_chunk(&self, chunk_id: &str) -> Result<bool> {
        let rows = self.conn().execute(
            "INSERT OR IGNORE INTO sync_chunks (chunk_id) VALUES (?1)",
            rusqlite::params![chunk_id],
        )?;
        Ok(rows > 0)
    }
}

fn row_to_sync_mutation(row: &rusqlite::Row<'_>) -> rusqlite::Result<SyncMutation> {
    Ok(SyncMutation {
        seq: row.get(0)?,
        entity: row.get(1)?,
        entity_key: row.get(2)?,
        op: row.get(3)?,
        payload: row.get(4)?,
        project: row.get(5)?,
        occurred_at: row.get(6)?,
        acked_at: row.get(7)?,
    })
}

fn row_to_sync_state(row: &rusqlite::Row<'_>) -> rusqlite::Result<SyncState> {
    Ok(SyncState {
        target_key: row.get(0)?,
        last_pushed_seq: row.get(1)?,
        last_pulled_seq: row.get(2)?,
        last_error: row.get(3)?,
        updated_at: row.get(4)?,
    })
}

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};

use super::observations::vec_to_json;
use super::{Database, Observation, Session};

const HOME_PREFIX: char = '~';

pub struct ImportBatch<'a> {
    pub sessions: &'a [Session],
    pub observations: &'a [Observation],
    pub replace: bool,
    pub commit: bool,
    pub chunk_id: Option<&'a str>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImportOutcome {
    pub sessions_imported: usize,
    pub sessions_skipped: usize,
    pub observations_imported: usize,
    pub observations_skipped: usize,
    pub observations_clamped: usize,
    pub embed_ids: Vec<i64>,
}

impl Database {
    pub fn import_batch(&self, batch: &ImportBatch<'_>) -> Result<ImportOutcome> {
        self.import_batch_with(batch, TopicKeyConflict::Insert)
    }

    pub fn import_synced_batch(&self, batch: &ImportBatch<'_>) -> Result<ImportOutcome> {
        self.import_batch_with(batch, TopicKeyConflict::LastWriterWins)
    }

    fn import_batch_with(
        &self,
        batch: &ImportBatch<'_>,
        topic_keys: TopicKeyConflict,
    ) -> Result<ImportOutcome> {
        let tx = self.immediate_transaction()?;
        if batch.replace {
            clear_all(&tx)?;
        }

        let mut outcome = ImportOutcome::default();
        let mut session_ids = HashMap::with_capacity(batch.sessions.len());
        for session in batch.sessions {
            let (id, inserted) = import_session(&tx, session)?;
            session_ids.insert(session.id, id);
            if inserted {
                outcome.sessions_imported += 1;
            } else {
                outcome.sessions_skipped += 1;
            }
        }

        let last_writer_wins = matches!(topic_keys, TopicKeyConflict::LastWriterWins);
        let rows = RowImport {
            topic_keys,
            batch_floor: if last_writer_wins {
                i64::MAX
            } else {
                max_observation_id(&tx)?
            },
        };
        let mut updated_in_place: HashSet<i64> = HashSet::new();
        for obs in batch.observations {
            let obs = if last_writer_wins {
                clamp_future_timestamp(&tx, obs)?
            } else {
                Cow::Borrowed(obs)
            };
            if matches!(obs, Cow::Owned(_)) {
                outcome.observations_clamped += 1;
            }
            let session_id = obs
                .session_id
                .and_then(|old| session_ids.get(&old).copied());
            match import_observation_row(&tx, &obs, session_id, rows)? {
                RowOutcome::Inserted(id) => {
                    outcome.observations_imported += 1;
                    if obs.deleted_at.is_none() {
                        outcome.embed_ids.push(id);
                    }
                }
                RowOutcome::UpdatedInPlace(id) => {
                    outcome.observations_imported += 1;
                    outcome.embed_ids.push(id);
                    updated_in_place.insert(id);
                }
                RowOutcome::Retired(id) => {
                    outcome.observations_imported += 1;
                    updated_in_place.insert(id);
                }
                RowOutcome::Skipped => outcome.observations_skipped += 1,
            }
        }
        if batch.chunk_id.is_none() {
            mark_for_git_sync_republish(&tx, &updated_in_place)?;
        }

        if let Some(chunk_id) = batch.chunk_id {
            tx.execute(
                "INSERT OR IGNORE INTO sync_chunks (chunk_id) VALUES (?1)",
                [chunk_id],
            )?;
        }
        if batch.commit {
            tx.commit()?;
        }
        Ok(outcome)
    }

    pub fn list_observation_ids_missing_vectors(&self) -> Result<Vec<i64>> {
        let mut stmt = self.conn().prepare(
            "SELECT o.id FROM observations o
             WHERE o.deleted_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM vec_observations v WHERE v.rowid = o.id)
             ORDER BY o.id",
        )?;
        let ids = stmt
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<i64>, _>>()?;
        Ok(ids)
    }
}

fn clear_all(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "INSERT INTO observations_fts(observations_fts) VALUES('delete-all');
         DELETE FROM vec_observations;
         DELETE FROM search_feedback;
         UPDATE user_prompts SET session_id = NULL WHERE session_id IS NOT NULL;
         DELETE FROM observations;
         DELETE FROM sessions;
         DELETE FROM sync_chunks;
         DELETE FROM sync_published_revisions;
         DELETE FROM git_sync_pending;
         DELETE FROM secret_allowlist;
         DELETE FROM sync_state WHERE target_key LIKE 'git:%';
         DELETE FROM meta WHERE key LIKE 'git_sync_revisions_indexed:%';",
    )?;
    Ok(())
}

/// git-sync publishes session directories relative to the home directory (`~/work/app`), so
/// a synced session also matches the local row holding the absolute path.
fn local_directory(directory: &str) -> Cow<'_, str> {
    let Some(rest) = directory.strip_prefix(HOME_PREFIX) else {
        return Cow::Borrowed(directory);
    };
    if !(rest.is_empty() || rest.starts_with('/')) {
        return Cow::Borrowed(directory);
    }
    match dirs::home_dir() {
        Some(home) => Cow::Owned(format!("{}{rest}", home.display())),
        None => Cow::Borrowed(directory),
    }
}

fn import_session(conn: &Connection, session: &Session) -> Result<(i64, bool)> {
    let local = local_directory(&session.directory);
    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM sessions
             WHERE project = ?1 AND directory IN (?2, ?4) AND started_at IS ?3
             ORDER BY id LIMIT 1",
            rusqlite::params![
                session.project,
                session.directory,
                session.started_at,
                local.as_ref()
            ],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = existing {
        fill_missing_summary(conn, id, session.summary.as_deref())?;
        return Ok((id, false));
    }

    let id_taken: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
        [session.id],
        |row| row.get(0),
    )?;
    let preferred_id = (!id_taken).then_some(session.id);
    conn.execute(
        "INSERT INTO sessions (id, project, directory, summary, started_at, ended_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            preferred_id,
            session.project,
            session.directory,
            session.summary,
            session.started_at,
            session.ended_at,
        ],
    )?;
    Ok((conn.last_insert_rowid(), true))
}

/// A summary written when the session ended reaches peers that matched the session earlier
/// without one. A local summary is never overwritten: sessions carry no revision to order them.
fn fill_missing_summary(conn: &Connection, id: i64, summary: Option<&str>) -> Result<()> {
    if summary.is_none() {
        return Ok(());
    }
    conn.execute(
        "UPDATE sessions SET summary = ?2 WHERE id = ?1 AND summary IS NULL",
        rusqlite::params![id, summary],
    )?;
    Ok(())
}

#[derive(Debug, Clone, Copy)]
enum TopicKeyConflict {
    Insert,
    LastWriterWins,
}

/// How one incoming row is matched. `batch_floor` is the highest observation id that existed
/// before this batch started: rows above it were written by the same batch, so they came from
/// the same source and never count as a local delete that blocks another incoming row.
#[derive(Debug, Clone, Copy)]
struct RowImport {
    topic_keys: TopicKeyConflict,
    batch_floor: i64,
}

enum RowOutcome {
    Inserted(i64),
    UpdatedInPlace(i64),
    Retired(i64),
    Skipped,
}

fn max_observation_id(conn: &Connection) -> Result<i64> {
    let id = conn.query_row("SELECT COALESCE(MAX(id), 0) FROM observations", [], |row| {
        row.get(0)
    })?;
    Ok(id)
}

/// A row updated in place keeps an id at or below the git-sync cursor and may carry an older
/// `updated_at`, so the checkpoint would never select it again. Queuing its id makes the next
/// git-sync cycle consider it whatever checkpoint a concurrent cycle writes; the
/// published-revision fingerprints still keep an already published revision out of the chunk.
/// Every mark takes a fresh `seq` from a counter in `meta` that never goes back down, so a
/// cycle that listed an older mark does not clear it even after the table emptied in between.
pub(super) fn mark_for_git_sync_republish(conn: &Connection, ids: &HashSet<i64>) -> Result<()> {
    for id in ids {
        let seq = next_git_sync_pending_seq(conn)?;
        conn.execute(
            "INSERT INTO git_sync_pending (observation_id, seq) VALUES (?1, ?2)
             ON CONFLICT(observation_id) DO UPDATE SET seq = excluded.seq",
            [*id, seq],
        )?;
    }
    Ok(())
}

const GIT_SYNC_PENDING_SEQ_KEY: &str = "git_sync_pending_seq";

fn next_git_sync_pending_seq(conn: &Connection) -> Result<i64> {
    let seq = conn.query_row(
        "INSERT INTO meta (key, value)
         VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM git_sync_pending))
         ON CONFLICT(key) DO UPDATE SET value = MAX(
             CAST(value AS INTEGER),
             (SELECT COALESCE(MAX(seq), 0) FROM git_sync_pending)
         ) + 1
         RETURNING CAST(value AS INTEGER)",
        [GIT_SYNC_PENDING_SEQ_KEY],
        |row| row.get(0),
    )?;
    Ok(seq)
}

const MAX_SYNC_CLOCK_SKEW: &str = "+5 minutes";

fn clamp_future_timestamp<'a>(
    conn: &Connection,
    obs: &'a Observation,
) -> Result<Cow<'a, Observation>> {
    let clamped: Option<String> = conn.query_row(
        "SELECT CASE
            WHEN datetime(?1) IS NULL OR datetime(?1) > datetime('now', ?2) THEN datetime('now')
         END",
        rusqlite::params![obs.updated_at, MAX_SYNC_CLOCK_SKEW],
        |row| row.get(0),
    )?;
    let Some(updated_at) = clamped else {
        return Ok(Cow::Borrowed(obs));
    };
    let mut obs = obs.clone();
    obs.updated_at = updated_at;
    Ok(Cow::Owned(obs))
}

fn live_origin_row(conn: &Connection, obs: &Observation) -> Result<Option<i64>> {
    let Some(origin_id) = obs.origin_id.as_deref() else {
        return Ok(None);
    };
    if obs.deleted_at.is_some() {
        return Ok(None);
    }
    let id = conn
        .query_row(
            "SELECT id FROM observations
             WHERE project = ?1 AND (origin_id = ?2 OR (origin_id IS NULL AND content_hash = ?2))
               AND topic_key IS ?3 AND deleted_at IS NULL
             ORDER BY datetime(updated_at) DESC, id DESC LIMIT 1",
            rusqlite::params![obs.project, origin_id, obs.topic_key],
            |row| row.get(0),
        )
        .optional()?;
    match id {
        Some(id) => Ok(Some(id)),
        None => renamed_origin_row(conn, obs, origin_id),
    }
}

/// The live row a newer revision renames: a scrub that redacts a `topic_key` keeps the origin
/// and bumps `revision_count`, so the peer row with the old key is updated, not duplicated.
/// It only applies when the origin names exactly one live row in the project, so topics that
/// share a backfilled origin (the content hash) never overwrite each other.
fn renamed_origin_row(
    conn: &Connection,
    obs: &Observation,
    origin_id: &str,
) -> Result<Option<i64>> {
    let id = conn
        .query_row(
            "SELECT MIN(id) FROM observations
             WHERE project = ?1 AND origin_id = ?2 AND deleted_at IS NULL
             HAVING COUNT(*) = 1
                AND MAX(topic_key IS NOT ?3) = 1
                AND MAX(revision_count) < ?4",
            rusqlite::params![obs.project, origin_id, obs.topic_key, obs.revision_count],
            |row| row.get(0),
        )
        .optional()?;
    Ok(id)
}

/// The live row an incoming tombstone retires: a scrub that retires a row bumps its
/// `revision_count`, so a strictly newer deleted revision of an origin that names exactly one
/// live row here replaces that row's text and deletes it. A plain delete keeps the revision
/// and is still not propagated.
fn retired_origin_row(conn: &Connection, obs: &Observation) -> Result<Option<i64>> {
    let (Some(origin_id), Some(_)) = (obs.origin_id.as_deref(), obs.deleted_at.as_deref()) else {
        return Ok(None);
    };
    let id = conn
        .query_row(
            "SELECT MIN(id) FROM observations
             WHERE project = ?1 AND origin_id = ?2 AND deleted_at IS NULL
             HAVING COUNT(*) = 1 AND MAX(revision_count) < ?3",
            rusqlite::params![obs.project, origin_id, obs.revision_count],
            |row| row.get(0),
        )
        .optional()?;
    Ok(id)
}

fn retire_with_revision(conn: &Connection, id: i64, obs: &Observation) -> Result<RowOutcome> {
    if !apply_newer_topic_revision(conn, id, obs)? {
        return Ok(RowOutcome::Skipped);
    }
    remove_observation_index(conn, id)?;
    conn.execute(
        "UPDATE observations SET deleted_at = COALESCE(datetime(?2), ?2) WHERE id = ?1",
        rusqlite::params![id, obs.deleted_at],
    )?;
    conn.execute("DELETE FROM vec_observations WHERE rowid = ?1", [id])?;
    Ok(RowOutcome::Retired(id))
}

fn live_topic_key_row(conn: &Connection, obs: &Observation) -> Result<Option<i64>> {
    let Some(topic_key) = obs.topic_key.as_deref() else {
        return Ok(None);
    };
    if obs.deleted_at.is_some() {
        return Ok(None);
    }
    let id = conn
        .query_row(
            "SELECT id FROM observations
             WHERE project = ?1 AND topic_key = ?2 AND deleted_at IS NULL
             ORDER BY datetime(updated_at) DESC, id DESC LIMIT 1",
            rusqlite::params![obs.project, topic_key],
            |row| row.get(0),
        )
        .optional()?;
    Ok(id)
}

fn live_same_content_row(conn: &Connection, obs: &Observation) -> Result<Option<i64>> {
    if obs.topic_key.is_some() || obs.deleted_at.is_some() {
        return Ok(None);
    }
    let id = conn
        .query_row(
            "SELECT id FROM observations
             WHERE project = ?1 AND content_hash = ?2 AND topic_key IS NULL
               AND deleted_at IS NULL
             ORDER BY datetime(updated_at) DESC, id DESC LIMIT 1",
            rusqlite::params![obs.project, obs.content_hash],
            |row| row.get(0),
        )
        .optional()?;
    Ok(id)
}

fn live_revision_target(conn: &Connection, obs: &Observation) -> Result<Option<i64>> {
    if let Some(id) = live_origin_row(conn, obs)? {
        return Ok(Some(id));
    }
    match live_topic_key_row(conn, obs)? {
        Some(id) => Ok(Some(id)),
        None => live_same_content_row(conn, obs),
    }
}

fn apply_newer_topic_revision(conn: &Connection, id: i64, obs: &Observation) -> Result<bool> {
    remove_observation_index(conn, id)?;
    let updated = conn.execute(
        "UPDATE observations SET
            type = ?2, title = ?3, content = ?4, concepts = ?5, facts = ?6, files = ?7,
            scope = ?8, content_hash = ?9, updated_at = COALESCE(datetime(?10), ?10),
            revision_count = ?11, topic_key = ?12
         WHERE id = ?1
           AND (?11 > revision_count
                OR (?11 = revision_count
                    AND (datetime(?10) > datetime(updated_at)
                         OR (datetime(?10) = datetime(updated_at) AND ?9 > content_hash))))",
        rusqlite::params![
            id,
            obs.obs_type,
            obs.title,
            obs.content,
            vec_to_json(&obs.concepts),
            vec_to_json(&obs.facts),
            vec_to_json(&obs.files),
            obs.scope,
            obs.content_hash,
            obs.updated_at,
            obs.revision_count,
            obs.topic_key,
        ],
    )?;
    index_observation(conn, id)?;
    Ok(updated > 0)
}

fn remove_observation_index(conn: &Connection, id: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO observations_fts(observations_fts, rowid, title, content, concepts, facts, type, project)
         SELECT 'delete', id, title, content, COALESCE(concepts, ''), COALESCE(facts, ''), type, project
         FROM observations WHERE id = ?1",
        [id],
    )?;
    Ok(())
}

fn index_observation(conn: &Connection, id: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO observations_fts(rowid, title, content, concepts, facts, type, project)
         SELECT id, title, content, COALESCE(concepts, ''), COALESCE(facts, ''), type, project
         FROM observations WHERE id = ?1",
        [id],
    )?;
    Ok(())
}

fn is_deleted_locally_after(
    conn: &Connection,
    obs: &Observation,
    batch_floor: i64,
) -> Result<bool> {
    let Some(origin_id) = obs.origin_id.as_deref() else {
        return Ok(false);
    };
    if obs.deleted_at.is_some() {
        return Ok(false);
    }
    let deleted: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM observations
             WHERE project = ?1 AND (origin_id = ?2 OR (origin_id IS NULL AND content_hash = ?2))
               AND topic_key IS ?3
               AND deleted_at IS NOT NULL
               AND datetime(deleted_at) >= COALESCE(datetime(?4), ?4)
               AND id <= ?5)",
        rusqlite::params![
            obs.project,
            origin_id,
            obs.topic_key,
            obs.updated_at,
            batch_floor
        ],
        |row| row.get(0),
    )?;
    Ok(deleted)
}

fn is_already_present(conn: &Connection, obs: &Observation, rows: RowImport) -> Result<bool> {
    match (rows.topic_keys, obs.deleted_at.is_some()) {
        (TopicKeyConflict::LastWriterWins, _) => is_present_in_any_state(conn, obs),
        (TopicKeyConflict::Insert, false) => is_present_live(conn, obs),
        (TopicKeyConflict::Insert, true) => is_tombstone_present(conn, obs, rows.batch_floor),
    }
}

fn is_present_live(conn: &Connection, obs: &Observation) -> Result<bool> {
    let exists = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM observations
             WHERE project = ?1 AND (?2 IS NULL OR topic_key = ?2) AND content_hash = ?3
               AND deleted_at IS NULL)",
        rusqlite::params![obs.project, obs.topic_key, obs.content_hash],
        |row| row.get(0),
    )?;
    Ok(exists)
}

fn is_tombstone_present(conn: &Connection, obs: &Observation, batch_floor: i64) -> Result<bool> {
    let exists = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM observations
             WHERE project = ?1
               AND id <= ?5
               AND (COALESCE(origin_id, content_hash) = COALESCE(?2, ?3)
                    OR (content_hash = ?3 AND (?4 IS NULL OR topic_key = ?4)
                        AND deleted_at IS NOT NULL)))",
        rusqlite::params![
            obs.project,
            obs.origin_id,
            obs.content_hash,
            obs.topic_key,
            batch_floor
        ],
        |row| row.get(0),
    )?;
    Ok(exists)
}

fn is_present_in_any_state(conn: &Connection, obs: &Observation) -> Result<bool> {
    let exists = match obs.topic_key.as_deref() {
        Some(topic_key) => conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM observations
                 WHERE project = ?1 AND topic_key = ?2 AND content_hash = ?3)",
            rusqlite::params![obs.project, topic_key, obs.content_hash],
            |row| row.get(0),
        )?,
        None => conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM observations WHERE project = ?1 AND content_hash = ?2)",
            [&obs.project, &obs.content_hash],
            |row| row.get(0),
        )?,
    };
    Ok(exists)
}

fn import_observation_row(
    conn: &Connection,
    obs: &Observation,
    session_id: Option<i64>,
    rows: RowImport,
) -> Result<RowOutcome> {
    let tombstone_target = match rows.topic_keys {
        TopicKeyConflict::LastWriterWins => retired_origin_row(conn, obs)?,
        TopicKeyConflict::Insert => None,
    };
    if let Some(id) = tombstone_target {
        return retire_with_revision(conn, id, obs);
    }
    let target = match rows.topic_keys {
        TopicKeyConflict::LastWriterWins => live_revision_target(conn, obs)?,
        TopicKeyConflict::Insert => match live_origin_row(conn, obs)? {
            Some(id) => Some(id),
            None => live_topic_key_row(conn, obs)?,
        },
    };
    if let Some(id) = target {
        if !apply_newer_topic_revision(conn, id, obs)? {
            return Ok(RowOutcome::Skipped);
        }
        conn.execute("DELETE FROM vec_observations WHERE rowid = ?1", [id])?;
        return Ok(RowOutcome::UpdatedInPlace(id));
    }

    if is_deleted_locally_after(conn, obs, rows.batch_floor)? {
        tracing::debug!(
            project = %obs.project,
            "skipping incoming edit of an observation deleted here afterwards"
        );
        return Ok(RowOutcome::Skipped);
    }
    if is_already_present(conn, obs, rows)? {
        return Ok(RowOutcome::Skipped);
    }

    conn.execute(
        "INSERT INTO observations (
            session_id, project, topic_key, type, title, content, concepts, facts, files,
            scope, tier, access_count, revision_count, content_hash,
            created_at, updated_at, deleted_at, origin_id
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                  COALESCE(datetime(?15), ?15), COALESCE(datetime(?16), ?16),
                  COALESCE(datetime(?17), ?17), COALESCE(?18, ?14))",
        rusqlite::params![
            session_id,
            obs.project,
            obs.topic_key,
            obs.obs_type,
            obs.title,
            obs.content,
            vec_to_json(&obs.concepts),
            vec_to_json(&obs.facts),
            vec_to_json(&obs.files),
            obs.scope,
            obs.tier,
            obs.access_count,
            obs.revision_count,
            obs.content_hash,
            obs.created_at,
            obs.updated_at,
            obs.deleted_at,
            obs.origin_id,
        ],
    )?;
    let id = conn.last_insert_rowid();

    if obs.deleted_at.is_none() {
        index_observation(conn, id)?;
    }
    Ok(RowOutcome::Inserted(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: i64, directory: &str) -> Session {
        Session {
            id,
            project: "proj".into(),
            directory: directory.into(),
            summary: None,
            started_at: "2026-12-01 10:00:00".into(),
            ended_at: None,
        }
    }

    fn observation(title: &str, content: &str) -> Observation {
        Observation {
            id: 1,
            session_id: None,
            project: "proj".into(),
            topic_key: None,
            obs_type: "discovery".into(),
            title: title.into(),
            content: content.into(),
            concepts: None,
            facts: None,
            files: None,
            scope: "project".into(),
            tier: "buffer".into(),
            access_count: 0,
            revision_count: 1,
            content_hash: super::super::observations::compute_content_hash(content),
            created_at: "2026-12-01 10:00:00".into(),
            updated_at: "2026-12-01 10:00:00".into(),
            deleted_at: None,
            origin_id: None,
            last_accessed_at: None,
        }
    }

    fn count(db: &Database, table: &str) -> i64 {
        db.conn()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    #[test]
    fn should_match_a_home_relative_synced_session_to_the_local_absolute_one() {
        let Some(home) = dirs::home_dir() else {
            return;
        };
        let db = Database::open_in_memory().unwrap();
        let local = format!("{}/work/app", home.display());
        let import = |sessions: &[Session]| {
            db.import_batch(&ImportBatch {
                sessions,
                observations: &[],
                replace: false,
                commit: true,
                chunk_id: None,
            })
            .unwrap()
        };
        import(&[session(1, &local)]);

        let outcome = import(&[session(1, "~/work/app")]);

        assert_eq!(outcome.sessions_skipped, 1);
        assert_eq!(count(&db, "sessions"), 1);
    }

    #[test]
    fn should_keep_a_git_sync_entry_requeued_after_it_was_listed() {
        let db = Database::open_in_memory().unwrap();
        db.import_batch(&ImportBatch {
            sessions: &[],
            observations: &[observation("row", "v1")],
            replace: false,
            commit: true,
            chunk_id: None,
        })
        .unwrap();
        let ids = HashSet::from([1]);
        mark_for_git_sync_republish(db.conn(), &ids).unwrap();
        let listed = db.list_git_sync_pending("proj").unwrap();
        mark_for_git_sync_republish(db.conn(), &ids).unwrap();

        db.clear_git_sync_pending(&listed).unwrap();

        let left: Vec<i64> = db
            .list_git_sync_pending("proj")
            .unwrap()
            .iter()
            .map(|p| p.observation_id)
            .collect();
        assert_eq!(left, vec![1]);
    }

    #[test]
    fn should_keep_a_requeue_when_an_overlapping_cycle_clears_an_older_listing() {
        let db = Database::open_in_memory().unwrap();
        db.import_batch(&ImportBatch {
            sessions: &[],
            observations: &[observation("row", "v1")],
            replace: false,
            commit: true,
            chunk_id: None,
        })
        .unwrap();
        let ids = HashSet::from([1]);
        mark_for_git_sync_republish(db.conn(), &ids).unwrap();
        let listed_by_a = db.list_git_sync_pending("proj").unwrap();
        let listed_by_b = db.list_git_sync_pending("proj").unwrap();
        db.clear_git_sync_pending(&listed_by_b).unwrap();
        mark_for_git_sync_republish(db.conn(), &ids).unwrap();

        db.clear_git_sync_pending(&listed_by_a).unwrap();

        let left: Vec<i64> = db
            .list_git_sync_pending("proj")
            .unwrap()
            .iter()
            .map(|p| p.observation_id)
            .collect();
        assert_eq!(left, vec![1]);
    }

    #[test]
    fn should_roll_back_whole_import_when_a_row_fails_midway() {
        let db = Database::open_in_memory().unwrap();
        db.conn()
            .execute_batch(
                "CREATE TRIGGER fail_on_boom BEFORE INSERT ON observations
                 WHEN NEW.title = 'boom'
                 BEGIN SELECT RAISE(ABORT, 'boom row'); END;",
            )
            .unwrap();
        let sessions = [session(1, "/work")];
        let observations = [
            observation("first", "first content"),
            observation("boom", "boom content"),
            observation("third", "third content"),
        ];

        let result = db.import_batch(&ImportBatch {
            sessions: &sessions,
            observations: &observations,
            replace: false,
            commit: true,
            chunk_id: None,
        });

        assert!(result.is_err());
        assert_eq!(count(&db, "observations"), 0);
        assert_eq!(count(&db, "sessions"), 0);
        assert_eq!(db.count_fts_entries().unwrap(), 0);
    }

    #[test]
    fn should_keep_existing_rows_when_replace_import_fails() {
        let db = Database::open_in_memory().unwrap();
        db.import_batch(&ImportBatch {
            sessions: &[],
            observations: &[observation("existing", "existing content")],
            replace: false,
            commit: true,
            chunk_id: None,
        })
        .unwrap();
        db.conn()
            .execute_batch(
                "CREATE TRIGGER fail_on_boom BEFORE INSERT ON observations
                 WHEN NEW.title = 'boom'
                 BEGIN SELECT RAISE(ABORT, 'boom row'); END;",
            )
            .unwrap();

        let result = db.import_batch(&ImportBatch {
            sessions: &[],
            observations: &[observation("boom", "boom content")],
            replace: true,
            commit: true,
            chunk_id: None,
        });

        assert!(result.is_err());
        assert_eq!(count(&db, "observations"), 1);
        assert_eq!(db.count_fts_entries().unwrap(), 1);
    }

    #[test]
    fn should_assign_new_session_id_when_exported_id_is_taken() {
        let db = Database::open_in_memory().unwrap();
        let local = db.create_session("proj", "/local").unwrap();
        let mut linked = observation("linked", "linked content");
        linked.session_id = Some(local);

        let outcome = db
            .import_batch(&ImportBatch {
                sessions: &[session(local, "/remote")],
                observations: &[linked],
                replace: false,
                commit: true,
                chunk_id: None,
            })
            .unwrap();

        assert_eq!(outcome.sessions_imported, 1);
        let remote_id: i64 = db
            .conn()
            .query_row(
                "SELECT id FROM sessions WHERE directory = '/remote'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_ne!(remote_id, local);
        let obs_session: Option<i64> = db
            .conn()
            .query_row(
                "SELECT session_id FROM observations WHERE title = 'linked'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(obs_session, Some(remote_id));
    }

    fn import_sessions(db: &Database, sessions: &[Session]) {
        db.import_batch(&ImportBatch {
            sessions,
            observations: &[],
            replace: false,
            commit: true,
            chunk_id: None,
        })
        .unwrap();
    }

    fn summaries(db: &Database) -> Vec<Option<String>> {
        let mut stmt = db
            .conn()
            .prepare("SELECT summary FROM sessions ORDER BY id")
            .unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    #[test]
    fn should_fill_the_summary_of_a_matched_session_that_has_none() {
        let db = Database::open_in_memory().unwrap();
        import_sessions(&db, &[session(1, "/work/app")]);
        let mut ended = session(1, "/work/app");
        ended.summary = Some("shipped the login fix".into());

        import_sessions(&db, &[ended]);

        assert_eq!(summaries(&db), vec![Some("shipped the login fix".into())]);
    }

    #[test]
    fn should_keep_the_local_summary_of_a_matched_session() {
        let db = Database::open_in_memory().unwrap();
        let mut local = session(1, "/work/app");
        local.summary = Some("local summary".into());
        import_sessions(&db, &[local]);
        let mut incoming = session(1, "/work/app");
        incoming.summary = Some("older summary".into());

        import_sessions(&db, &[incoming]);

        assert_eq!(summaries(&db), vec![Some("local summary".into())]);
    }

    fn synced(db: &Database, observations: &[Observation]) -> ImportOutcome {
        db.import_synced_batch(&ImportBatch {
            sessions: &[],
            observations,
            replace: false,
            commit: true,
            chunk_id: None,
        })
        .unwrap()
    }

    #[test]
    fn should_import_synced_row_whose_content_exists_only_in_another_project() {
        let db = Database::open_in_memory().unwrap();
        let mut local = observation("local", "shared content");
        local.project = "other".into();
        synced(&db, &[local]);

        let outcome = synced(&db, &[observation("remote", "shared content")]);

        assert_eq!(outcome.observations_imported, 1);
        assert_eq!(count(&db, "observations"), 2);
    }

    #[test]
    fn should_not_resurrect_locally_deleted_row_with_same_content() {
        let db = Database::open_in_memory().unwrap();
        let mut deleted = observation("gone", "deleted content");
        deleted.deleted_at = Some("2026-12-02 10:00:00".into());
        synced(&db, &[deleted]);

        let outcome = synced(&db, &[observation("gone", "deleted content")]);

        assert_eq!(outcome.observations_imported, 0);
        assert_eq!(outcome.observations_skipped, 1);
    }

    #[test]
    fn should_update_row_matched_by_origin_id_when_content_changed() {
        let db = Database::open_in_memory().unwrap();
        let mut first = observation("note", "first draft");
        first.origin_id = Some("origin-1".into());
        synced(&db, &[first]);
        let mut edited = observation("note", "second draft");
        edited.origin_id = Some("origin-1".into());
        edited.revision_count = 2;

        let outcome = synced(&db, &[edited]);

        assert_eq!(outcome.observations_imported, 1);
        assert_eq!(count(&db, "observations"), 1);
        let content: String = db
            .conn()
            .query_row("SELECT content FROM observations", [], |row| row.get(0))
            .unwrap();
        assert_eq!(content, "second draft");
    }

    #[test]
    fn should_match_local_row_without_origin_id_by_its_content_hash() {
        let db = Database::open_in_memory().unwrap();
        let first = observation("note", "first draft");
        synced(&db, std::slice::from_ref(&first));
        db.conn()
            .execute_batch("UPDATE observations SET origin_id = NULL")
            .unwrap();
        let mut edited = observation("note", "second draft");
        edited.origin_id = Some(first.content_hash.clone());
        edited.revision_count = 2;

        synced(&db, &[edited]);

        assert_eq!(count(&db, "observations"), 1);
        let content: String = db
            .conn()
            .query_row("SELECT content FROM observations", [], |row| row.get(0))
            .unwrap();
        assert_eq!(content, "second draft");
    }

    fn insert_topic_row(db: &Database, key: &str, content: &str, origin: &str) {
        db.conn()
            .execute(
                "INSERT INTO observations (project, topic_key, type, title, content, content_hash,
                                           created_at, updated_at, origin_id)
                 VALUES ('proj', ?1, 'decision', ?1, ?2, ?3,
                         '2026-12-01 10:00:00', '2026-12-01 10:00:00', ?4)",
                rusqlite::params![
                    key,
                    content,
                    super::super::observations::compute_content_hash(content),
                    origin
                ],
            )
            .unwrap();
        index_observation(db.conn(), db.conn().last_insert_rowid()).unwrap();
    }

    fn topic_content(db: &Database, key: &str) -> Vec<String> {
        let mut stmt = db
            .conn()
            .prepare(
                "SELECT content FROM observations
                 WHERE topic_key = ?1 AND deleted_at IS NULL ORDER BY id",
            )
            .unwrap();
        stmt.query_map([key], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<String>, _>>()
            .unwrap()
    }

    #[test]
    fn should_update_only_matching_topic_when_two_topics_share_a_backfilled_origin() {
        let db = Database::open_in_memory().unwrap();
        let shared_origin = super::super::observations::compute_content_hash("TBD");
        insert_topic_row(&db, "arch/x", "TBD", &shared_origin);
        insert_topic_row(&db, "arch/y", "TBD", &shared_origin);
        let mut edit = observation("arch/y", "decided: oidc");
        edit.topic_key = Some("arch/y".into());
        edit.origin_id = Some(shared_origin);
        edit.revision_count = 2;
        edit.updated_at = "2026-12-02 10:00:00".into();

        let outcome = synced(&db, &[edit]);

        assert_eq!(outcome.observations_imported, 1);
        assert_eq!(topic_content(&db, "arch/x"), vec!["TBD"]);
        assert_eq!(topic_content(&db, "arch/y"), vec!["decided: oidc"]);
    }

    #[test]
    fn should_not_rename_either_topic_when_a_backfilled_origin_is_shared() {
        let db = Database::open_in_memory().unwrap();
        let shared_origin = super::super::observations::compute_content_hash("TBD");
        insert_topic_row(&db, "arch/x", "TBD", &shared_origin);
        insert_topic_row(&db, "arch/y", "TBD", &shared_origin);
        let mut renamed = observation("arch/z", "TBD");
        renamed.topic_key = Some("arch/z".into());
        renamed.origin_id = Some(shared_origin);
        renamed.revision_count = 2;

        synced(&db, &[renamed]);

        assert_eq!(topic_content(&db, "arch/x"), vec!["TBD"]);
        assert_eq!(topic_content(&db, "arch/y"), vec!["TBD"]);
        assert_eq!(topic_content(&db, "arch/z"), vec!["TBD"]);
    }

    #[test]
    fn should_not_rename_a_topic_with_an_older_revision_of_its_origin() {
        let db = Database::open_in_memory().unwrap();
        insert_topic_row(&db, "arch/x", "TBD", "origin-x");
        let mut stale = observation("arch/old", "TBD");
        stale.topic_key = Some("arch/old".into());
        stale.origin_id = Some("origin-x".into());
        stale.revision_count = 1;

        synced(&db, &[stale]);

        assert_eq!(topic_content(&db, "arch/x"), vec!["TBD"]);
    }

    #[test]
    fn should_import_remote_topic_whose_content_matches_another_local_topic() {
        let db = Database::open_in_memory().unwrap();
        insert_topic_row(&db, "arch/x", "same text", "origin-x");
        let mut remote = observation("arch/y", "same text");
        remote.topic_key = Some("arch/y".into());
        remote.origin_id = Some("origin-y".into());

        let outcome = synced(&db, &[remote]);

        assert_eq!(outcome.observations_imported, 1);
        assert_eq!(topic_content(&db, "arch/y"), vec!["same text"]);
    }

    fn deleted_origin_row(db: &Database, deleted_at: &str) {
        let mut row = observation("note", "original");
        row.origin_id = Some("origin-del".into());
        row.deleted_at = Some(deleted_at.into());
        synced(db, &[row]);
    }

    fn peer_edit(updated_at: &str) -> Observation {
        let mut edit = observation("note", "peer edit");
        edit.origin_id = Some("origin-del".into());
        edit.revision_count = 2;
        edit.updated_at = updated_at.into();
        edit
    }

    #[test]
    fn should_skip_peer_edit_made_before_the_local_delete() {
        let db = Database::open_in_memory().unwrap();
        deleted_origin_row(&db, "2026-12-05 10:00:00");

        let outcome = synced(&db, &[peer_edit("2026-12-03 10:00:00")]);

        assert_eq!(outcome.observations_imported, 0);
        assert_eq!(outcome.observations_skipped, 1);
    }

    #[test]
    fn should_import_peer_edit_made_after_the_local_delete() {
        let db = Database::open_in_memory().unwrap();
        deleted_origin_row(&db, "2026-12-05 10:00:00");

        let outcome = synced(&db, &[peer_edit("2026-12-06 10:00:00")]);

        assert_eq!(outcome.observations_imported, 1);
    }

    fn deleted_then_resaved(origin_deleted: &str, origin_live: &str) -> Vec<Observation> {
        let mut tombstone = observation("x", "same text");
        tombstone.id = 1;
        tombstone.origin_id = Some(origin_deleted.into());
        tombstone.deleted_at = Some("2026-12-01 10:00:00".into());
        let mut live = observation("x", "same text");
        live.id = 2;
        live.origin_id = Some(origin_live.into());
        vec![tombstone, live]
    }

    fn import_rows(db: &Database, observations: &[Observation], replace: bool) -> ImportOutcome {
        db.import_batch(&ImportBatch {
            sessions: &[],
            observations,
            replace,
            commit: true,
            chunk_id: None,
        })
        .unwrap()
    }

    fn live_and_deleted(db: &Database) -> (i64, i64) {
        db.conn()
            .query_row(
                "SELECT SUM(deleted_at IS NULL), SUM(deleted_at IS NOT NULL) FROM observations",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    #[test]
    fn should_keep_live_row_whose_content_matches_a_tombstone_on_replace_import() {
        let db = Database::open_in_memory().unwrap();
        import_rows(&db, &[observation("old", "old content")], false);
        let rows = deleted_then_resaved("origin-deleted", "origin-live");

        let outcome = import_rows(&db, &rows, true);

        assert_eq!(outcome.observations_imported, 2);
        assert_eq!(live_and_deleted(&db), (1, 1));
        assert_eq!(outcome.embed_ids.len(), 1);
    }

    #[test]
    fn should_keep_live_row_whose_content_matches_a_tombstone_when_importing_into_empty_db() {
        let db = Database::open_in_memory().unwrap();
        let rows = deleted_then_resaved("origin-deleted", "origin-live");

        import_rows(&db, &rows, false);

        assert_eq!(live_and_deleted(&db), (1, 1));
    }

    #[test]
    fn should_keep_live_legacy_row_sharing_a_backfilled_origin_with_a_tombstone() {
        let db = Database::open_in_memory().unwrap();
        let hash = super::super::observations::compute_content_hash("same text");
        let rows = deleted_then_resaved(&hash, &hash);

        import_rows(&db, &rows, true);

        assert_eq!(live_and_deleted(&db), (1, 1));
    }

    #[test]
    fn should_keep_tombstone_exported_after_a_live_row_with_the_same_content() {
        let db = Database::open_in_memory().unwrap();
        let mut rows = deleted_then_resaved("origin-deleted", "origin-live");
        rows.reverse();

        import_rows(&db, &rows, true);

        assert_eq!(live_and_deleted(&db), (1, 1));
    }

    #[test]
    fn should_skip_every_row_when_the_same_export_is_imported_twice() {
        let db = Database::open_in_memory().unwrap();
        let rows = deleted_then_resaved("origin-deleted", "origin-live");
        import_rows(&db, &rows, false);

        let outcome = import_rows(&db, &rows, false);

        assert_eq!(outcome.observations_imported, 0);
        assert_eq!(live_and_deleted(&db), (1, 1));
    }

    #[test]
    fn should_not_resurrect_a_row_deleted_here_when_merging_an_older_export() {
        let db = Database::open_in_memory().unwrap();
        let mut deleted = observation("x", "same text");
        deleted.origin_id = Some("origin-1".into());
        deleted.deleted_at = Some("2026-12-05 10:00:00".into());
        import_rows(&db, &[deleted], false);
        let mut old_copy = observation("x", "same text");
        old_copy.origin_id = Some("origin-1".into());

        let outcome = import_rows(&db, &[old_copy], false);

        assert_eq!(outcome.observations_imported, 0);
        assert_eq!(live_and_deleted(&db), (0, 1));
    }

    #[test]
    fn should_keep_every_tombstone_that_shares_content_on_replace_import() {
        let db = Database::open_in_memory().unwrap();
        let mut first = observation("x", "same text");
        first.origin_id = Some("origin-a".into());
        first.deleted_at = Some("2026-12-01 10:00:00".into());
        let mut second = observation("x", "same text");
        second.id = 2;
        second.origin_id = Some("origin-b".into());
        second.deleted_at = Some("2026-12-02 10:00:00".into());

        let outcome = import_rows(&db, &[first, second], true);

        assert_eq!(outcome.observations_imported, 2);
        assert_eq!(live_and_deleted(&db), (0, 2));
    }

    #[test]
    fn should_update_edited_row_without_topic_key_in_place_on_merge_import() {
        let db = Database::open_in_memory().unwrap();
        let mut original = observation("note", "first draft");
        original.origin_id = Some("origin-1".into());
        import_rows(&db, &[original], false);
        let mut edited = observation("note", "second draft");
        edited.origin_id = Some("origin-1".into());
        edited.revision_count = 2;
        edited.updated_at = "2026-12-02 10:00:00".into();

        let outcome = import_rows(&db, &[edited], false);

        assert_eq!(outcome.observations_imported, 1);
        assert_eq!(live_and_deleted(&db), (1, 0));
        let content: String = db
            .conn()
            .query_row("SELECT content FROM observations", [], |row| row.get(0))
            .unwrap();
        assert_eq!(content, "second draft");
    }

    #[test]
    fn should_write_nothing_when_commit_is_false() {
        let db = Database::open_in_memory().unwrap();

        let outcome = db
            .import_batch(&ImportBatch {
                sessions: &[session(1, "/work")],
                observations: &[observation("a", "a content")],
                replace: false,
                commit: false,
                chunk_id: None,
            })
            .unwrap();

        assert_eq!(outcome.observations_imported, 1);
        assert_eq!(count(&db, "observations"), 0);
        assert_eq!(count(&db, "sessions"), 0);
    }
}

use anyhow::Result;
use rusqlite::Connection;

pub(crate) const CURRENT_VERSION: i64 = 11;
const ORIGIN_BACKFILL_META_KEY: &str = "origin_id_backfilled";

pub fn migrate(conn: &Connection) -> Result<()> {
    let version = get_schema_version(conn);

    if version >= CURRENT_VERSION {
        return backfill_origin_ids(conn);
    }

    if version < 1 {
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS meta (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sessions (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                project     TEXT NOT NULL,
                directory   TEXT NOT NULL,
                summary     TEXT,
                started_at  TEXT DEFAULT (datetime('now')),
                ended_at    TEXT
            );

            CREATE TABLE IF NOT EXISTS observations (
                id              INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id      INTEGER REFERENCES sessions(id),
                project         TEXT NOT NULL,
                topic_key       TEXT,
                type            TEXT NOT NULL,
                title           TEXT NOT NULL,
                content         TEXT NOT NULL,
                concepts        TEXT,
                facts           TEXT,
                files           TEXT,
                scope           TEXT DEFAULT 'project',
                tier            TEXT DEFAULT 'buffer',
                access_count    INTEGER DEFAULT 0,
                revision_count  INTEGER DEFAULT 1,
                content_hash    TEXT NOT NULL,
                embedding       BLOB,
                created_at      TEXT DEFAULT (datetime('now')),
                updated_at      TEXT DEFAULT (datetime('now')),
                deleted_at      TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_observations_project
                ON observations(project);
            CREATE INDEX IF NOT EXISTS idx_observations_topic_key
                ON observations(project, topic_key);
            CREATE INDEX IF NOT EXISTS idx_observations_content_hash
                ON observations(content_hash);
            CREATE INDEX IF NOT EXISTS idx_observations_type
                ON observations(type);
            CREATE INDEX IF NOT EXISTS idx_observations_tier
                ON observations(tier);

            CREATE VIRTUAL TABLE IF NOT EXISTS observations_fts USING fts5(
                title, content, concepts, facts, type, project,
                content=observations,
                content_rowid=id,
                tokenize='porter unicode61'
            );

            CREATE VIRTUAL TABLE IF NOT EXISTS vec_observations USING vec0(
                embedding float[384]
            );
            ",
        )?;

        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '1')",
            [],
        )?;
    }

    if version < 2 {
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS user_prompts (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id  INTEGER REFERENCES sessions(id),
                content     TEXT NOT NULL,
                project     TEXT,
                created_at  TEXT DEFAULT (datetime('now'))
            );

            CREATE VIRTUAL TABLE IF NOT EXISTS prompts_fts USING fts5(
                content,
                project,
                tokenize='porter unicode61'
            );
            ",
        )?;

        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '2')",
            [],
        )?;
    }

    if version < 3 {
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS sync_mutations (
                seq         INTEGER PRIMARY KEY AUTOINCREMENT,
                entity      TEXT NOT NULL,
                entity_key  TEXT NOT NULL,
                op          TEXT NOT NULL,
                payload     TEXT NOT NULL,
                project     TEXT NOT NULL,
                occurred_at TEXT NOT NULL DEFAULT (datetime('now')),
                acked_at    TEXT
            );

            CREATE TABLE IF NOT EXISTS sync_state (
                target_key      TEXT PRIMARY KEY,
                last_pushed_seq INTEGER DEFAULT 0,
                last_pulled_seq INTEGER DEFAULT 0,
                last_error      TEXT,
                updated_at      TEXT DEFAULT (datetime('now'))
            );

            CREATE TABLE IF NOT EXISTS sync_chunks (
                chunk_id    TEXT PRIMARY KEY,
                imported_at TEXT DEFAULT (datetime('now'))
            );

            CREATE INDEX IF NOT EXISTS idx_sync_mutations_unacked
                ON sync_mutations(seq) WHERE acked_at IS NULL;
            ",
        )?;

        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '3')",
            [],
        )?;
    }

    if version < 4 {
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS search_feedback (
                id              INTEGER PRIMARY KEY AUTOINCREMENT,
                query_text      TEXT NOT NULL,
                observation_id  INTEGER REFERENCES observations(id),
                session_id      INTEGER REFERENCES sessions(id),
                created_at      TEXT DEFAULT (datetime('now'))
            );

            CREATE INDEX IF NOT EXISTS idx_search_feedback_observation
                ON search_feedback(observation_id);
            ",
        )?;

        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '4')",
            [],
        )?;
    }

    if version < 5 {
        let tx = begin_migration_step(conn)?;
        if get_schema_version(&tx) < 5 {
            migrate_to_v5(&tx)?;
        }
        tx.commit()?;
    }

    if version < 6 {
        let tx = begin_migration_step(conn)?;
        if get_schema_version(&tx) < 6 {
            migrate_to_v6(&tx)?;
        }
        tx.commit()?;
    }

    if version < 7 {
        let tx = begin_migration_step(conn)?;
        if get_schema_version(&tx) < 7 {
            migrate_to_v7(&tx)?;
        }
        tx.commit()?;
    }

    if version < 8 {
        let tx = begin_migration_step(conn)?;
        if get_schema_version(&tx) < 8 {
            migrate_to_v8(&tx)?;
        }
        tx.commit()?;
    }

    if version < 9 {
        let tx = begin_migration_step(conn)?;
        if get_schema_version(&tx) < 9 {
            migrate_to_v9(&tx)?;
        }
        tx.commit()?;
    }

    if version < 10 {
        let tx = begin_migration_step(conn)?;
        if get_schema_version(&tx) < 10 {
            migrate_to_v10(&tx)?;
        }
        tx.commit()?;
    }

    if version < 11 {
        let tx = begin_migration_step(conn)?;
        if get_schema_version(&tx) < 11 {
            migrate_to_v11(&tx)?;
        }
        tx.commit()?;
    }

    Ok(())
}

fn begin_migration_step(conn: &Connection) -> Result<rusqlite::Transaction<'_>> {
    Ok(rusqlite::Transaction::new_unchecked(
        conn,
        rusqlite::TransactionBehavior::Immediate,
    )?)
}

fn migrate_to_v5(tx: &Connection) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO meta (key, value)
             SELECT 'embedding_model', ?1
             WHERE EXISTS (SELECT 1 FROM vec_observations)",
        [crate::embed::DEFAULT_EMBEDDING_MODEL],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO meta (key, value)
             SELECT 'embedding_dimension', ?1
             WHERE EXISTS (SELECT 1 FROM meta WHERE key = 'embedding_model')",
        [crate::embed::EMBEDDING_DIMENSION.to_string()],
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '5')",
        [],
    )?;
    Ok(())
}

fn migrate_to_v6(tx: &Connection) -> Result<()> {
    if !has_column(tx, "observations", "origin_id")? {
        tx.execute_batch("ALTER TABLE observations ADD COLUMN origin_id TEXT;")?;
    }
    tx.execute_batch(
        "
        UPDATE observations SET origin_id = content_hash WHERE origin_id IS NULL;
        CREATE INDEX IF NOT EXISTS idx_observations_origin
            ON observations(project, origin_id);
        INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '6');
        INSERT OR REPLACE INTO meta (key, value) VALUES ('origin_id_backfilled', '1');
        ",
    )?;
    Ok(())
}

fn migrate_to_v7(tx: &Connection) -> Result<()> {
    tx.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS sync_published_revisions (
            fingerprint TEXT PRIMARY KEY
        ) WITHOUT ROWID;
        INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '7');
        ",
    )?;
    Ok(())
}

fn migrate_to_v8(tx: &Connection) -> Result<()> {
    tx.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS secret_allowlist (
            entity      TEXT NOT NULL,
            entity_id   INTEGER NOT NULL,
            fingerprint TEXT NOT NULL,
            reason      TEXT,
            created_at  TEXT NOT NULL DEFAULT (datetime('now')),
            PRIMARY KEY (entity, entity_id)
        ) WITHOUT ROWID;
        INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '8');
        ",
    )?;
    Ok(())
}

fn migrate_to_v9(tx: &Connection) -> Result<()> {
    tx.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS git_sync_pending (
            observation_id INTEGER PRIMARY KEY
        );
        INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '9');
        ",
    )?;
    Ok(())
}

fn migrate_to_v10(tx: &Connection) -> Result<()> {
    let has_seq: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('git_sync_pending') WHERE name = 'seq')",
        [],
        |row| row.get(0),
    )?;
    if !has_seq {
        tx.execute(
            "ALTER TABLE git_sync_pending ADD COLUMN seq INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '10')",
        [],
    )?;
    Ok(())
}

/// Reads record their time in `last_accessed_at` so `updated_at` only moves on content edits,
/// which keeps it usable as the last-writer-wins clock for sync and import.
fn migrate_to_v11(tx: &Connection) -> Result<()> {
    if !has_column(tx, "observations", "last_accessed_at")? {
        tx.execute(
            "ALTER TABLE observations ADD COLUMN last_accessed_at TEXT",
            [],
        )?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '11')",
        [],
    )?;
    Ok(())
}

fn backfill_origin_ids(conn: &Connection) -> Result<()> {
    let done: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key = ?1)",
        [ORIGIN_BACKFILL_META_KEY],
        |row| row.get(0),
    )?;
    if done {
        return Ok(());
    }
    let result = conn.execute_batch(
        "BEGIN IMMEDIATE;
         UPDATE observations SET origin_id = content_hash WHERE origin_id IS NULL;
         INSERT OR REPLACE INTO meta (key, value) VALUES ('origin_id_backfilled', '1');
         COMMIT;",
    );
    if let Err(e) = result {
        let _ = conn.execute_batch("ROLLBACK;");
        tracing::warn!("origin_id backfill deferred to the next open: {e}");
    }
    Ok(())
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let exists = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
        [table, column],
        |row| row.get(0),
    )?;
    Ok(exists)
}

fn get_schema_version(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT value FROM meta WHERE key = 'schema_version'",
        [],
        |row| {
            let val: String = row.get(0)?;
            Ok(val.parse::<i64>().unwrap_or(0))
        },
    )
    .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn downgrade_to_v4(conn: &Connection) {
        conn.execute_batch(
            "DELETE FROM meta WHERE key IN ('embedding_model', 'embedding_dimension');
             UPDATE meta SET value = '4' WHERE key = 'schema_version';",
        )
        .unwrap();
    }

    fn fresh_connection() -> Connection {
        crate::db::register_vec_extension();
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        conn
    }

    fn meta(conn: &Connection, key: &str) -> Option<String> {
        conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .ok()
    }

    fn strip_to_v4_columns(conn: &Connection) {
        conn.execute_batch(
            "DROP INDEX IF EXISTS idx_observations_origin;
             ALTER TABLE observations DROP COLUMN origin_id;
             ALTER TABLE observations DROP COLUMN last_accessed_at;
             ALTER TABLE git_sync_pending DROP COLUMN seq;
             DELETE FROM meta WHERE key = 'origin_id_backfilled';",
        )
        .unwrap();
        downgrade_to_v4(conn);
    }

    #[test]
    fn should_add_every_new_column_when_migrating_a_v4_layout() {
        let conn = fresh_connection();
        strip_to_v4_columns(&conn);
        conn.execute(
            "INSERT INTO observations (project, type, title, content, content_hash)
             VALUES ('proj', 'note', 't', 'c', 'hash-v4')",
            [],
        )
        .unwrap();
        let had_origin = has_column(&conn, "observations", "origin_id").unwrap();

        migrate(&conn).unwrap();

        let origin: Option<String> = conn
            .query_row("SELECT origin_id FROM observations", [], |row| row.get(0))
            .unwrap();
        assert!(!had_origin);
        assert_eq!(origin.as_deref(), Some("hash-v4"));
        assert!(has_column(&conn, "observations", "last_accessed_at").unwrap());
        assert!(has_column(&conn, "git_sync_pending", "seq").unwrap());
        assert_eq!(get_schema_version(&conn), CURRENT_VERSION);
    }

    #[test]
    fn should_backfill_default_model_when_legacy_db_has_vectors() {
        let conn = fresh_connection();
        downgrade_to_v4(&conn);
        let blob: Vec<u8> = vec![0u8; crate::embed::EMBEDDING_DIMENSION * 4];
        conn.execute(
            "INSERT INTO vec_observations(rowid, embedding) VALUES (1, ?1)",
            [blob],
        )
        .unwrap();

        migrate(&conn).unwrap();

        assert_eq!(
            meta(&conn, "embedding_model").as_deref(),
            Some(crate::embed::DEFAULT_EMBEDDING_MODEL)
        );
        assert_eq!(meta(&conn, "embedding_dimension").as_deref(), Some("384"));
        assert_eq!(get_schema_version(&conn), CURRENT_VERSION);
    }

    #[test]
    fn should_keep_stored_model_when_migrating_legacy_db() {
        let conn = fresh_connection();
        downgrade_to_v4(&conn);
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('embedding_model', 'BGESmallENV15')",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        assert_eq!(
            meta(&conn, "embedding_model").as_deref(),
            Some("BGESmallENV15")
        );
        assert_eq!(meta(&conn, "embedding_dimension").as_deref(), Some("384"));
    }

    #[test]
    fn should_backfill_origin_id_from_content_hash_when_migrating_v5_db() {
        let conn = fresh_connection();
        conn.execute(
            "INSERT INTO observations (project, type, title, content, content_hash)
             VALUES ('proj', 'note', 't', 'c', 'hash-1')",
            [],
        )
        .unwrap();
        conn.execute_batch(
            "UPDATE observations SET origin_id = NULL;
             UPDATE meta SET value = '5' WHERE key = 'schema_version';",
        )
        .unwrap();

        migrate(&conn).unwrap();

        let origin: Option<String> = conn
            .query_row("SELECT origin_id FROM observations", [], |row| row.get(0))
            .unwrap();
        assert_eq!(origin.as_deref(), Some("hash-1"));
        assert_eq!(get_schema_version(&conn), CURRENT_VERSION);
    }

    #[test]
    fn should_not_record_model_when_legacy_db_has_no_vectors() {
        let conn = fresh_connection();
        downgrade_to_v4(&conn);

        migrate(&conn).unwrap();

        assert_eq!(meta(&conn, "embedding_model"), None);
        assert_eq!(meta(&conn, "embedding_dimension"), None);
    }

    #[test]
    fn should_backfill_origin_id_once_when_v6_db_has_no_backfill_flag() {
        let conn = fresh_connection();
        conn.execute(
            "INSERT INTO observations (project, type, title, content, content_hash)
             VALUES ('proj', 'note', 't', 'c', 'hash-2')",
            [],
        )
        .unwrap();
        conn.execute(
            "DELETE FROM meta WHERE key = ?1",
            [ORIGIN_BACKFILL_META_KEY],
        )
        .unwrap();

        migrate(&conn).unwrap();

        let origin: Option<String> = conn
            .query_row("SELECT origin_id FROM observations", [], |row| row.get(0))
            .unwrap();
        assert_eq!(origin.as_deref(), Some("hash-2"));
        assert_eq!(meta(&conn, ORIGIN_BACKFILL_META_KEY).as_deref(), Some("1"));
    }

    #[test]
    fn should_not_rescan_for_missing_origin_ids_after_backfill_ran() {
        let conn = fresh_connection();
        conn.execute(
            "INSERT INTO observations (project, type, title, content, content_hash)
             VALUES ('proj', 'note', 't', 'c', 'hash-3')",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        let origin: Option<String> = conn
            .query_row("SELECT origin_id FROM observations", [], |row| row.get(0))
            .unwrap();
        assert_eq!(origin, None);
    }
}

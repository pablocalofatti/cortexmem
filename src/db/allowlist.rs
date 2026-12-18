use anyhow::Result;

use super::Database;

/// A row the user declared free of secrets. `fingerprint` hashes the row's scanned text when
/// the allowance was given, so any later edit makes the allowance stale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretAllowance {
    pub entity: String,
    pub entity_id: i64,
    pub fingerprint: String,
    pub reason: Option<String>,
    pub created_at: String,
}

impl Database {
    pub fn allow_secret_row(
        &self,
        entity: &str,
        entity_id: i64,
        fingerprint: &str,
        reason: Option<&str>,
    ) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO secret_allowlist (entity, entity_id, fingerprint, reason)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![entity, entity_id, fingerprint, reason],
        )?;
        Ok(())
    }

    pub fn revoke_secret_allowance(&self, entity: &str, entity_id: i64) -> Result<bool> {
        let removed = self.conn().execute(
            "DELETE FROM secret_allowlist WHERE entity = ?1 AND entity_id = ?2",
            rusqlite::params![entity, entity_id],
        )?;
        Ok(removed > 0)
    }

    pub fn list_secret_allowances(&self) -> Result<Vec<SecretAllowance>> {
        let mut stmt = self.conn().prepare(
            "SELECT entity, entity_id, fingerprint, reason, created_at
             FROM secret_allowlist ORDER BY entity, entity_id",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(SecretAllowance {
                    entity: row.get(0)?,
                    entity_id: row.get(1)?,
                    fingerprint: row.get(2)?,
                    reason: row.get(3)?,
                    created_at: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_replace_an_existing_allowance_for_the_same_row() {
        let db = Database::open_in_memory().unwrap();
        db.allow_secret_row("observation", 1, "old", None).unwrap();

        db.allow_secret_row("observation", 1, "new", Some("doc example"))
            .unwrap();

        let rows = db.list_secret_allowances().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].fingerprint, "new");
        assert_eq!(rows[0].reason.as_deref(), Some("doc example"));
    }

    #[test]
    fn should_report_whether_a_revoke_removed_anything() {
        let db = Database::open_in_memory().unwrap();
        db.allow_secret_row("session", 4, "fp", None).unwrap();

        assert!(db.revoke_secret_allowance("session", 4).unwrap());
        assert!(!db.revoke_secret_allowance("session", 4).unwrap());
    }
}

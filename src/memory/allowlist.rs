use std::collections::{HashMap, HashSet};

use anyhow::Result;
use sha2::{Digest, Sha256};

use super::MemoryManager;
use super::gate::{Allowance, RowRef, observation_fields};
use crate::db::{Database, Observation, SecretAllowance, Session};
use crate::sync::git::home_relative_directory;

const OBSERVATION_ENTITY: &str = "observation";
const SESSION_ENTITY: &str = "session";
const FIELD_SEPARATOR: u8 = 0;

fn entity_of(row: RowRef) -> (&'static str, i64) {
    match row {
        RowRef::Observation(id) => (OBSERVATION_ENTITY, id),
        RowRef::Session(id) => (SESSION_ENTITY, id),
    }
}

fn row_of(allowance: &SecretAllowance) -> Option<RowRef> {
    match allowance.entity.as_str() {
        OBSERVATION_ENTITY => Some(RowRef::Observation(allowance.entity_id)),
        SESSION_ENTITY => Some(RowRef::Session(allowance.entity_id)),
        _ => None,
    }
}

fn hash_fields<'a>(fields: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut hasher = Sha256::new();
    for (field, text) in fields {
        hasher.update(field.as_bytes());
        hasher.update([FIELD_SEPARATOR]);
        hasher.update(text.as_bytes());
        hasher.update([FIELD_SEPARATOR]);
    }
    format!("{:x}", hasher.finalize())
}

/// Hash of every field the gates scan, so editing any of them invalidates an allowance.
pub fn observation_fingerprint(obs: &Observation) -> String {
    hash_fields(observation_fields(obs))
}

/// Hash of the session directory and summary. The directory is hashed home-relative, the
/// form git-sync scans, so the export and git-sync gates agree on one fingerprint.
pub fn session_fingerprint(session: &Session) -> String {
    let directory = home_relative_directory(&session.directory, dirs::home_dir().as_deref());
    hash_fields([
        ("directory", directory.as_str()),
        ("summary", session.summary.as_deref().unwrap_or_default()),
    ])
}

/// Rows let through the gates: the persistent allowlist (only while a row's fingerprint still
/// matches) plus rows allowed for this run with `--allow-ids`.
#[derive(Debug, Clone, Default)]
pub struct Allowlist {
    stored: HashMap<RowRef, String>,
    this_run: HashSet<RowRef>,
    live_observations: HashMap<i64, Observation>,
}

impl Allowlist {
    pub fn load(db: &Database, this_run: &[RowRef]) -> Result<Self> {
        let stored: HashMap<RowRef, String> = db
            .list_secret_allowances()?
            .into_iter()
            .filter_map(|a| row_of(&a).map(|row| (row, a.fingerprint)))
            .collect();
        let mut live_observations = HashMap::new();
        for (row, fingerprint) in &stored {
            let RowRef::Observation(id) = *row else {
                continue;
            };
            if let Some(obs) = db.get_observation(id)?
                && observation_fingerprint(&obs) == *fingerprint
            {
                live_observations.insert(id, obs);
            }
        }
        Ok(Self {
            stored,
            this_run: this_run.iter().copied().collect(),
            live_observations,
        })
    }

    fn allows(&self, row: RowRef, fingerprint: impl FnOnce() -> String) -> bool {
        if self.this_run.contains(&row) {
            return true;
        }
        self.stored
            .get(&row)
            .is_some_and(|stored| *stored == fingerprint())
    }
}

impl Allowance for Allowlist {
    fn allows_observation(&self, obs: &Observation) -> bool {
        self.allows(RowRef::Observation(obs.id), || observation_fingerprint(obs))
    }

    fn allows_session(&self, session: &Session) -> bool {
        self.allows(RowRef::Session(session.id), || session_fingerprint(session))
    }

    fn allowed_live_observation(&self, id: i64) -> Option<&Observation> {
        self.live_observations.get(&id)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AllowOutcome {
    pub allowed: Vec<RowRef>,
    pub missing: Vec<RowRef>,
    /// Allowed rows that also hold a known token format, which stays blocked.
    pub still_blocked: Vec<RowRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllowanceStatus {
    Current,
    Stale,
    RowMissing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowanceEntry {
    pub row: RowRef,
    pub reason: Option<String>,
    pub created_at: String,
    pub status: AllowanceStatus,
}

enum StoredRow {
    Observation(Box<Observation>),
    Session(Session),
}

impl MemoryManager {
    fn stored_row(&self, row: RowRef) -> Result<Option<StoredRow>> {
        Ok(match row {
            RowRef::Observation(id) => self
                .db
                .get_observation(id)?
                .map(|obs| StoredRow::Observation(Box::new(obs))),
            RowRef::Session(id) => self.db.get_session(id)?.map(StoredRow::Session),
        })
    }

    fn has_hard_finding(&self, stored: &StoredRow) -> bool {
        let texts: Vec<&str> = match stored {
            StoredRow::Observation(obs) => observation_fields(obs)
                .into_iter()
                .map(|(_, t)| t)
                .collect(),
            StoredRow::Session(session) => std::iter::once(session.directory.as_str())
                .chain(session.summary.as_deref())
                .collect(),
        };
        texts
            .into_iter()
            .any(|text| self.detector.detect(text).iter().any(|f| f.hard))
    }

    /// Persistently let `rows` through the gates as they are now; an edit revokes it.
    pub fn allow_secret_rows(&self, rows: &[RowRef], reason: Option<&str>) -> Result<AllowOutcome> {
        let mut outcome = AllowOutcome::default();
        for &row in rows {
            let Some(stored) = self.stored_row(row)? else {
                outcome.missing.push(row);
                continue;
            };
            let fingerprint = match &stored {
                StoredRow::Observation(obs) => observation_fingerprint(obs),
                StoredRow::Session(session) => session_fingerprint(session),
            };
            let (entity, id) = entity_of(row);
            self.db.allow_secret_row(entity, id, &fingerprint, reason)?;
            if self.has_hard_finding(&stored) {
                outcome.still_blocked.push(row);
            }
            outcome.allowed.push(row);
        }
        Ok(outcome)
    }

    pub fn revoke_secret_rows(&self, rows: &[RowRef]) -> Result<Vec<RowRef>> {
        let mut revoked = Vec::with_capacity(rows.len());
        for &row in rows {
            let (entity, id) = entity_of(row);
            if self.db.revoke_secret_allowance(entity, id)? {
                revoked.push(row);
            }
        }
        Ok(revoked)
    }

    pub fn list_secret_allowances(&self) -> Result<Vec<AllowanceEntry>> {
        let mut entries = Vec::new();
        for allowance in self.db.list_secret_allowances()? {
            let Some(row) = row_of(&allowance) else {
                continue;
            };
            let current = self.stored_row(row)?.map(|stored| match stored {
                StoredRow::Observation(obs) => observation_fingerprint(&obs),
                StoredRow::Session(session) => session_fingerprint(&session),
            });
            let status = match current {
                None => AllowanceStatus::RowMissing,
                Some(fp) if fp == allowance.fingerprint => AllowanceStatus::Current,
                Some(_) => AllowanceStatus::Stale,
            };
            entries.push(AllowanceEntry {
                row,
                reason: allowance.reason,
                created_at: allowance.created_at,
                status,
            });
        }
        Ok(entries)
    }
}

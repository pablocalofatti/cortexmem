use anyhow::Result;
use rusqlite::{OptionalExtension, params};

use super::Database;
use super::vector::embedding_to_blob;

pub(crate) const EMBEDDING_MODEL_META_KEY: &str = "embedding_model";
pub(crate) const EMBEDDING_DIMENSION_META_KEY: &str = "embedding_dimension";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredEmbeddingModel {
    pub name: String,
    pub dimension: Option<usize>,
}

impl Database {
    pub fn stored_embedding_model(&self) -> Result<Option<StoredEmbeddingModel>> {
        let name: Option<String> = self
            .conn()
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                [EMBEDDING_MODEL_META_KEY],
                |row| row.get(0),
            )
            .optional()?;
        let Some(name) = name else {
            return Ok(None);
        };
        let dimension: Option<String> = self
            .conn()
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                [EMBEDDING_DIMENSION_META_KEY],
                |row| row.get(0),
            )
            .optional()?;
        Ok(Some(StoredEmbeddingModel {
            name,
            dimension: dimension.and_then(|d| d.parse().ok()),
        }))
    }

    pub fn record_embedding_model(&self, name: &str, dimension: usize) -> Result<()> {
        let tx = self.immediate_transaction()?;
        write_model_meta(&tx, name, dimension)?;
        tx.commit()?;
        Ok(())
    }

    pub fn replace_all_vectors(&self, vectors: &[(i64, Vec<f32>)], model: &str) -> Result<()> {
        let dimension = crate::embed::model_dimension(model)
            .ok_or_else(|| anyhow::anyhow!("Unknown embedding model: {model}"))?;
        let tx = self.immediate_transaction()?;
        tx.execute("DELETE FROM vec_observations", [])?;
        {
            let mut stmt =
                tx.prepare("INSERT INTO vec_observations(rowid, embedding) VALUES (?1, ?2)")?;
            for (rowid, embedding) in vectors {
                if embedding.len() != dimension {
                    anyhow::bail!(
                        "vector for observation {rowid} has dimension {}, expected {dimension}",
                        embedding.len()
                    );
                }
                stmt.execute(params![rowid, embedding_to_blob(embedding)])?;
            }
        }
        write_model_meta(&tx, model, dimension)?;
        tx.commit()?;
        Ok(())
    }
}

fn write_model_meta(conn: &rusqlite::Connection, name: &str, dimension: usize) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
        params![EMBEDDING_MODEL_META_KEY, name],
    )?;
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
        params![EMBEDDING_DIMENSION_META_KEY, dimension.to_string()],
    )?;
    Ok(())
}

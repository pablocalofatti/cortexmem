use anyhow::Result;

use crate::db::{Database, StoredEmbeddingModel};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelState {
    Matched,
    Mismatch { stored: String, configured: String },
}

impl ModelState {
    pub fn allows_vector_writes(&self) -> bool {
        match self {
            Self::Matched => true,
            Self::Mismatch { .. } => false,
        }
    }

    pub fn mismatch_message(&self) -> Option<String> {
        match self {
            Self::Matched => None,
            Self::Mismatch { stored, configured } => Some(format!(
                "stored vectors were built with embedding model '{stored}' but config.toml selects '{configured}'; \
                 vector writes and vector search are disabled until you run `cortexmem reindex`"
            )),
        }
    }
}

pub fn reconcile_embedding_model(db: &Database, configured: &str) -> Result<ModelState> {
    let configured_dimension = configured_model_dimension(configured)?;
    let Some(stored) = db.stored_embedding_model()? else {
        db.record_embedding_model(configured, configured_dimension)?;
        return Ok(ModelState::Matched);
    };
    let needs_dimension = stored.dimension.is_none();
    let state = compare_embedding_model(stored, configured, configured_dimension);
    if !state.allows_vector_writes() && db.count_vector_entries()? == 0 {
        db.record_embedding_model(configured, configured_dimension)?;
        return Ok(ModelState::Matched);
    }
    if needs_dimension && state == ModelState::Matched {
        db.record_embedding_model(configured, configured_dimension)?;
    }
    Ok(state)
}

pub(crate) fn current_embedding_model_state(db: &Database, configured: &str) -> Result<ModelState> {
    let configured_dimension = configured_model_dimension(configured)?;
    Ok(match db.stored_embedding_model()? {
        Some(stored) => compare_embedding_model(stored, configured, configured_dimension),
        None => ModelState::Matched,
    })
}

fn configured_model_dimension(configured: &str) -> Result<usize> {
    crate::embed::model_dimension(configured)
        .ok_or_else(|| anyhow::anyhow!("Unknown embedding model: {configured}"))
}

fn compare_embedding_model(
    stored: StoredEmbeddingModel,
    configured: &str,
    configured_dimension: usize,
) -> ModelState {
    let dimension_matches = stored
        .dimension
        .is_none_or(|dimension| dimension == configured_dimension);
    if stored.name != configured || !dimension_matches {
        return ModelState::Mismatch {
            stored: stored.name,
            configured: configured.to_string(),
        };
    }
    ModelState::Matched
}

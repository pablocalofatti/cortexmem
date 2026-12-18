mod model;
mod pipeline;

pub use model::{
    DEFAULT_EMBEDDING_MODEL, EMBEDDING_DIMENSION, EmbeddingManager, ModelStatus, model_dimension,
    parse_model_name,
};
pub use pipeline::build_search_text;

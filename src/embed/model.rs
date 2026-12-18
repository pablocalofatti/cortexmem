use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use fastembed::{EmbeddingModel, TextEmbedding, TextInitOptions};

const MODEL_DIR_NAME: &str = "models";
pub const DEFAULT_EMBEDDING_MODEL: &str = "AllMiniLML6V2";
pub const EMBEDDING_DIMENSION: usize = 384;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelStatus {
    NotDownloaded,
    Ready,
}

/// Parse a config model name string to a fastembed EmbeddingModel variant.
pub fn parse_model_name(name: &str) -> Option<EmbeddingModel> {
    match name {
        "AllMiniLML6V2" => Some(EmbeddingModel::AllMiniLML6V2),
        "BGESmallENV15" => Some(EmbeddingModel::BGESmallENV15),
        "AllMiniLML12V2" => Some(EmbeddingModel::AllMiniLML12V2),
        _ => None,
    }
}

pub fn model_dimension(name: &str) -> Option<usize> {
    parse_model_name(name).map(|_| EMBEDDING_DIMENSION)
}

pub struct EmbeddingManager {
    cache_dir: PathBuf,
    model: Mutex<Option<TextEmbedding>>,
    model_name: String,
}

impl EmbeddingManager {
    pub fn new(cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            cache_dir: cache_dir.into(),
            model: Mutex::new(None),
            model_name: DEFAULT_EMBEDDING_MODEL.to_string(),
        }
    }

    pub fn new_with_model(cache_dir: impl Into<PathBuf>, model_name: &str) -> Self {
        Self {
            cache_dir: cache_dir.into(),
            model: Mutex::new(None),
            model_name: model_name.to_string(),
        }
    }

    pub fn model_name(&self) -> &str {
        &self.model_name
    }

    pub fn new_with_download(cache_dir: impl Into<PathBuf>, model_name: &str) -> Result<Self> {
        let cache_dir = cache_dir.into();
        let model = Self::load_model_for(&cache_dir, model_name)?;
        Ok(Self {
            cache_dir,
            model: Mutex::new(Some(model)),
            model_name: model_name.to_string(),
        })
    }

    pub fn default_cache_dir() -> PathBuf {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".cortexmem")
    }

    pub fn is_model_available(&self) -> bool {
        let guard = self.model.lock().unwrap_or_else(|e| e.into_inner());
        guard.is_some()
    }

    pub fn model_status(&self) -> ModelStatus {
        if self.is_model_available() {
            ModelStatus::Ready
        } else {
            ModelStatus::NotDownloaded
        }
    }

    pub fn download_model(&self) -> Result<()> {
        let model = Self::load_model_for(&self.cache_dir, &self.model_name)?;
        let mut guard = self.model.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(model);
        Ok(())
    }

    pub fn embed(&self, text: &str) -> Result<Vec<f32>> {
        let mut guard = self.model.lock().unwrap_or_else(|e| e.into_inner());
        let model = guard.as_mut().ok_or_else(|| {
            anyhow::anyhow!("Embedding model not downloaded. Run `cortexmem model download` first.")
        })?;

        let embeddings = model.embed(vec![text], None)?;
        embeddings
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("No embedding returned"))
    }

    pub fn embed_batch(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        let mut guard = self.model.lock().unwrap_or_else(|e| e.into_inner());
        let model = guard
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Embedding model not downloaded"))?;

        let embeddings = model.embed(texts, None)?;
        Ok(embeddings)
    }

    fn load_model_for(cache_dir: &Path, model_name: &str) -> Result<TextEmbedding> {
        #[cfg(feature = "ort-load-dynamic")]
        load_onnxruntime(&onnxruntime_dylib_path())?;
        let embedding_model = parse_model_name(model_name)
            .ok_or_else(|| anyhow::anyhow!("Unknown embedding model: {model_name}"))?;
        let options = TextInitOptions::new(embedding_model)
            .with_cache_dir(cache_dir.join(MODEL_DIR_NAME))
            .with_show_download_progress(true);
        TextEmbedding::try_new(options)
    }
}

#[cfg(feature = "ort-load-dynamic")]
const ORT_DYLIB_PATH_ENV: &str = "ORT_DYLIB_PATH";

#[cfg(all(feature = "ort-load-dynamic", target_os = "macos"))]
const DEFAULT_ONNXRUNTIME_DYLIB: &str = "libonnxruntime.dylib";

#[cfg(all(feature = "ort-load-dynamic", not(target_os = "macos")))]
const DEFAULT_ONNXRUNTIME_DYLIB: &str = "libonnxruntime.so";

#[cfg(feature = "ort-load-dynamic")]
fn onnxruntime_dylib_path() -> PathBuf {
    match std::env::var(ORT_DYLIB_PATH_ENV) {
        Ok(path) if !path.is_empty() => PathBuf::from(path),
        _ => PathBuf::from(DEFAULT_ONNXRUNTIME_DYLIB),
    }
}

#[cfg(feature = "ort-load-dynamic")]
fn load_onnxruntime(path: &Path) -> Result<()> {
    ort::init_from(path).map(|_| ()).map_err(|e| {
        anyhow::anyhow!(
            "ONNX Runtime could not be loaded from {} ({e}). Install it (e.g. `brew install onnxruntime`) or set {ORT_DYLIB_PATH_ENV} to the libonnxruntime path.",
            path.display()
        )
    })
}

#[cfg(all(test, feature = "ort-load-dynamic"))]
mod load_dynamic_tests {
    use super::*;

    #[test]
    fn should_return_error_instead_of_panicking_when_onnxruntime_dylib_is_missing() {
        let missing = Path::new("/nonexistent/cortexmem-test/libonnxruntime.dylib");

        let result = load_onnxruntime(missing);

        let message = format!("{:#}", result.expect_err("missing dylib must fail"));
        assert!(message.contains("ORT_DYLIB_PATH"));
    }
}

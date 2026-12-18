#[cfg(feature = "cloud")]
pub mod cloud;
mod confirm;
pub mod doctor;
pub mod export;
pub mod project;
pub mod scrub;
pub mod secrets;
pub mod serve;
pub mod setup;
pub mod sync;

use std::path::PathBuf;

use anyhow::Result;

use crate::config::Config;
use crate::mcp::CortexMemServer;
use crate::project::{DEFAULT_PROJECT, ProjectAliases, detect_project_in};

/// Resolve the database path. Respects `CORTEXMEM_DB` env var, falling back to
/// platform default (~/.local/share/cortexmem/cortexmem.db on Linux,
/// ~/Library/Application Support/cortexmem/cortexmem.db on macOS).
pub fn db_path() -> PathBuf {
    std::env::var("CORTEXMEM_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            dirs::data_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("cortexmem")
                .join("cortexmem.db")
        })
}

/// Infer the project from the git main worktree (or the cwd basename), applying configured aliases.
pub(crate) fn detect_project() -> String {
    let aliases = project_aliases();
    match std::env::current_dir() {
        Ok(dir) => detect_project_in(&dir, &aliases),
        Err(_) => DEFAULT_PROJECT.to_string(),
    }
}

pub(crate) fn project_aliases() -> ProjectAliases {
    ProjectAliases::new(&Config::load().projects.aliases)
}

/// Load config.toml, refusing to continue when it cannot be parsed or holds invalid
/// redaction patterns, so a broken security config never silently disables redaction.
pub(crate) fn load_config() -> Result<Config> {
    Config::try_load().map_err(|e| {
        anyhow::anyhow!("{e:#}\n(run `cortexmem doctor` to check the config; nothing was changed)")
    })
}

/// Open DB and create a server instance for CLI operations. Fails on a broken config.
pub fn open_server() -> Result<CortexMemServer> {
    open_server_with(&load_config()?)
}

/// Open DB with the lenient config loader, for diagnostics that must run on a broken config.
pub fn open_server_for_diagnostics() -> Result<CortexMemServer> {
    open_server_with(&Config::load())
}

fn open_server_with(config: &Config) -> Result<CortexMemServer> {
    let server = CortexMemServer::open(&db_path(), config)?;
    if let Some(message) = server.embedding_model_state()?.mismatch_message() {
        eprintln!("warning: {message}");
    }
    Ok(server)
}

pub fn run_save(
    title: String,
    content: String,
    obs_type: String,
    topic_key: Option<String>,
    concepts: Option<Vec<String>>,
    facts: Option<Vec<String>>,
    files: Option<Vec<String>>,
) -> Result<()> {
    let server = open_server()?;
    let project = detect_project();

    let result = server.call_save(
        &project, &title, &content, &obs_type, concepts, facts, files, topic_key, None,
    )?;

    println!(
        "Saved observation id={} (embedded={}, redacted={})",
        result.id, result.was_embedded, result.redacted
    );
    Ok(())
}

pub fn run_search(
    query: String,
    limit: usize,
    obs_type: Option<String>,
    project: Option<String>,
) -> Result<()> {
    let server = open_server()?;
    let project = project.unwrap_or_else(detect_project);

    let results = server.call_search(
        &query,
        Some(&project),
        obs_type.as_deref(),
        None,
        Some(limit),
    );

    if results.is_empty() {
        println!("No results found.");
        return Ok(());
    }

    for r in &results {
        println!(
            "[{}] {} ({}) — score: {:.4}",
            r.id, r.title, r.obs_type, r.score,
        );
    }
    Ok(())
}

pub fn run_get(id: i64) -> Result<()> {
    let server = open_server()?;
    match server.call_get(id)? {
        Some(obs) => {
            println!("# {} (id: {})", obs.title, obs.id);
            println!(
                "Type: {} | Tier: {} | Scope: {}",
                obs.obs_type, obs.tier, obs.scope
            );
            if let Some(ref concepts) = obs.concepts
                && !concepts.is_empty()
            {
                println!("Concepts: {}", concepts.join(", "));
            }
            if let Some(ref facts) = obs.facts
                && !facts.is_empty()
            {
                println!("Facts: {}", facts.join("; "));
            }
            println!(
                "Accesses: {} | Revisions: {}",
                obs.access_count, obs.revision_count
            );
            println!("Created: {} | Updated: {}", obs.created_at, obs.updated_at);
            println!("\n{}", obs.content);
        }
        None => println!("Observation {id} not found."),
    }
    Ok(())
}

pub fn run_stats() -> Result<()> {
    let server = open_server()?;
    let stats = server.call_stats(None)?;

    println!("Total observations: {}", stats.total);
    println!("\nBy tier:");
    for (tier, count) in &stats.by_tier {
        println!("  {tier}: {count}");
    }
    println!("\nBy type:");
    for (t, count) in &stats.by_type {
        println!("  {t}: {count}");
    }
    if let Some(hint) = server.memory_lock().embedding_hint()? {
        println!("\n{hint}");
    }
    Ok(())
}

pub fn run_model_status() -> Result<()> {
    let server = open_server()?;
    println!("Embedding model: {}", server.embedding_model_summary());
    Ok(())
}

pub fn run_model_download() -> Result<()> {
    let server = open_server()?;
    let mgr = server.memory_lock();
    match mgr.embed_mgr() {
        Some(e) => {
            println!("Downloading embedding model {}...", e.model_name());
            e.download_model()?;
            println!("Model ready.");
        }
        None => println!("Embedding model: disabled (no cache directory)"),
    }
    Ok(())
}

pub fn run_reindex(missing: bool) -> Result<()> {
    let model = load_config()?.embedding.model;
    let server = open_server()?;
    if missing {
        println!("Embedding observations without vectors using model: {model}");
        let (embedded, failed) = server.call_embed_missing()?;
        println!("Reindex --missing complete: {embedded} embedded, {failed} failed.");
        return Ok(());
    }

    println!("Reindexing with model: {model}");
    let report = server.call_reindex()?;
    println!(
        "Reindex complete: {} embedded, {} failed.",
        report.embedded, report.failed
    );
    Ok(())
}

const AUTO_TAG_FACT_LIMIT: usize = 3;

/// Backfill auto-generated concepts and facts. Fails on a broken config like every other
/// command that opens the database.
pub fn run_auto_tag(all: bool) -> Result<()> {
    let config = load_config()?;
    let detector =
        crate::memory::detect::Detector::from_config(&config.redaction, &config.detection);
    let path = db_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let db = crate::db::Database::open(&path)?;
    let ids = if all {
        db.list_all_observation_ids()?
    } else {
        db.list_observations_without_concepts()?
    };

    println!("Auto-tagging {} observations...", ids.len());
    let mut updated = 0;
    for id in &ids {
        if auto_tag_observation(&db, &detector, *id)? {
            updated += 1;
        }
    }
    println!(
        "Auto-tagged {updated} observations ({} skipped).",
        ids.len() - updated
    );
    Ok(())
}

fn auto_tag_observation(
    db: &crate::db::Database,
    detector: &crate::memory::detect::Detector,
    id: i64,
) -> Result<bool> {
    let Some(obs) = db.get_observation(id)? else {
        return Ok(false);
    };
    let text = format!("{} {}", obs.title, obs.content);
    let keywords = crate::memory::autotag::extract_safe_keywords(
        &text,
        crate::memory::autotag::DEFAULT_KEYWORD_LIMIT,
        detector,
    );
    let facts = crate::memory::autotag::extract_facts(&obs.content, AUTO_TAG_FACT_LIMIT);
    let concepts_update = (!keywords.is_empty()).then_some(&keywords);
    let facts_update = (!facts.is_empty()).then_some(&facts);
    if concepts_update.is_none() && facts_update.is_none() {
        return Ok(false);
    }
    db.update_observation_fields(id, None, None, concepts_update, facts_update, None)?;
    if let Err(e) = db.remove_from_fts(id) {
        tracing::warn!("Could not drop the old search entry of observation {id}: {e}");
    }
    db.sync_observation_to_fts(id)?;
    Ok(true)
}

pub fn run_compact() -> Result<()> {
    let server = open_server()?;
    let stats = server.call_compact(None)?;
    println!(
        "Compaction complete: {} promoted, {} archived, {} unchanged",
        stats.promoted, stats.archived, stats.unchanged,
    );
    Ok(())
}

pub fn run_delete(id: i64, hard: bool) -> Result<()> {
    let server = open_server()?;
    if hard {
        server.call_hard_delete(id)?;
        println!("Observation {id} permanently deleted.");
    } else {
        server.call_delete(id)?;
        println!("Observation {id} soft-deleted.");
    }
    Ok(())
}

pub fn run_save_prompt(content: String, project: Option<String>) -> Result<()> {
    let server = open_server()?;
    let project = project.unwrap_or_else(detect_project);
    let result = server.call_save_prompt(None, &content, Some(&project))?;
    println!(
        "{}",
        crate::mcp::protocol::format_prompt_save_result(&result)
    );
    Ok(())
}

pub fn run_recent_prompts(project: Option<String>, limit: i64) -> Result<()> {
    let server = open_server()?;
    let project = project.unwrap_or_else(detect_project);
    let prompts = server.call_recent_prompts(Some(&project), limit)?;
    if prompts.is_empty() {
        println!("No prompts found.");
        return Ok(());
    }
    for p in &prompts {
        println!("[{}] {} — {}", p.id, p.created_at, p.content);
    }
    Ok(())
}

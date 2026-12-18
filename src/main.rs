use clap::{Parser, Subcommand};

#[cfg(feature = "cloud")]
use cortexmem::cli::cloud::CloudAction;

#[derive(Parser)]
#[command(
    name = "cortexmem",
    version,
    about = "Persistent vector memory for AI coding agents"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Launch MCP server (stdio transport)
    Mcp,
    /// Save an observation to memory
    Save {
        #[arg(short, long)]
        title: String,
        #[arg(short, long)]
        content: String,
        #[arg(long, default_value = "discovery")]
        r#type: String,
        #[arg(long)]
        topic_key: Option<String>,
        #[arg(long, value_delimiter = ',')]
        concepts: Option<Vec<String>>,
        #[arg(long, value_delimiter = ',')]
        facts: Option<Vec<String>>,
        #[arg(long, value_delimiter = ',')]
        files: Option<Vec<String>>,
    },
    /// Search memories
    Search {
        query: String,
        #[arg(short, long, default_value = "20")]
        limit: usize,
        #[arg(long)]
        r#type: Option<String>,
        #[arg(long)]
        project: Option<String>,
    },
    /// Get full observation by ID
    Get { id: i64 },
    /// Show database statistics
    Stats,
    /// Manage embedding model
    Model {
        #[command(subcommand)]
        action: ModelAction,
    },
    /// Run compaction (promote/archive observations by decay rules)
    Compact,
    /// Export memories (optionally filtered) to a JSON file; soft-deleted rows are kept unless --exclude-deleted
    Export {
        /// File to write (default: cortexmem-export.json in the current directory)
        #[arg(short, long)]
        output: Option<std::path::PathBuf>,
        #[command(flatten)]
        filters: ExportFilterArgs,
        /// Leave soft-deleted observations out (marks the export partial, so `import --replace` refuses it without --force)
        #[arg(long)]
        exclude_deleted: bool,
        /// Export even if rows contain detected secrets
        #[arg(long)]
        allow_secrets: bool,
        /// Let these rows (e.g. 12,session:3) through the secret gate for this export only; known token formats stay blocked
        #[arg(long, value_delimiter = ',', value_parser = clap::value_parser!(cortexmem::memory::gate::RowRef))]
        allow_ids: Vec<cortexmem::memory::gate::RowRef>,
    },
    /// Import memories from a JSON export file
    Import {
        file: std::path::PathBuf,
        /// Replace all existing data instead of merging
        #[arg(long)]
        replace: bool,
        /// Validate and report counts without writing
        #[arg(long)]
        dry_run: bool,
        /// Allow --replace with a partial (filtered or incremental) export
        #[arg(long, requires = "replace")]
        force: bool,
        /// Skip the --replace confirmation prompt
        #[arg(long, requires = "replace", conflicts_with = "dry_run")]
        yes: bool,
    },
    /// Set up cortexmem for your AI agent (interactive wizard)
    Setup,
    /// Delete an observation by ID
    Delete {
        id: i64,
        /// Permanently remove from all tables (default: soft-delete only)
        #[arg(long)]
        hard: bool,
    },
    /// Save a user prompt to the prompt log
    SavePrompt {
        content: String,
        #[arg(long)]
        project: Option<String>,
    },
    /// List recent prompts for a project
    RecentPrompts {
        #[arg(long)]
        project: Option<String>,
        #[arg(short, long, default_value = "10")]
        limit: i64,
    },
    /// Start HTTP API server on the given host and port (requires a bearer token)
    Serve {
        #[arg(short, long, default_value = "7437")]
        port: u16,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// Allow binding to a non-loopback host
        #[arg(long)]
        allow_remote: bool,
        /// Allow cross-origin requests from this origin (repeatable)
        #[arg(long = "cors-origin")]
        cors_origins: Vec<String>,
        /// Print the bearer token to stdout
        #[arg(long)]
        show_token: bool,
    },
    /// Launch interactive TUI dashboard
    Tui,
    /// Git-based team sync
    GitSync {
        #[command(subcommand)]
        action: GitSyncAction,
    },
    /// Run diagnostic checks on the cortexmem installation
    Doctor {
        /// Attempt to auto-fix detected issues
        #[arg(long)]
        fix: bool,
    },
    /// Backfill auto-generated concepts and facts for observations that don't have them
    AutoTag {
        /// Process all observations, not just those missing concepts
        #[arg(long)]
        all: bool,
    },
    /// Re-embed every observation with the configured model (old vectors kept until the new ones are built)
    Reindex {
        /// Only embed observations that have no vector yet
        #[arg(long)]
        missing: bool,
    },
    /// Inspect and consolidate project names
    Project {
        #[command(subcommand)]
        action: ProjectAction,
    },
    /// Redact secrets already stored (irreversible; asks to confirm unless --yes). Without --ids: the save-time known token formats in memories, prompts, feedback, sessions and sync payloads. With --ids: also the gate heuristics, only in those rows and their sync payloads
    Scrub {
        /// Report what would be redacted, with masked before/after text, without writing
        #[arg(long)]
        dry_run: bool,
        /// Only scrub rows of this single project (default: every project)
        #[arg(long, conflicts_with = "ids")]
        project: Option<String>,
        /// Rows a gate refused, e.g. 12,session:3: redact every detected secret in them, heuristic matches included
        #[arg(long, value_delimiter = ',', value_parser = clap::value_parser!(cortexmem::memory::gate::RowRef))]
        ids: Vec<cortexmem::memory::gate::RowRef>,
        /// Skip the confirmation prompt
        #[arg(long, conflicts_with = "dry_run")]
        yes: bool,
    },
    /// Manage rows allowed through the export, git-sync and cloud secret gates
    Secrets {
        #[command(subcommand)]
        action: SecretsAction,
    },
    #[cfg(feature = "cloud")]
    /// Cloud sync server and management
    Cloud {
        #[command(subcommand)]
        action: CloudAction,
    },
}

#[derive(clap::Args)]
struct ExportFilterArgs {
    /// Only export these projects (repeatable or comma-separated, so a name containing a comma cannot be given here; rename it with `project merge`)
    #[arg(long, value_delimiter = ',')]
    project: Vec<String>,
    /// Only export these observation types (repeatable or comma-separated)
    #[arg(long = "type", value_delimiter = ',')]
    types: Vec<String>,
    /// Observation ids to leave out (repeatable or comma-separated)
    #[arg(long, value_delimiter = ',')]
    exclude_ids: Vec<i64>,
    /// File with observation ids to leave out (comma, space or newline separated; # comments)
    #[arg(long)]
    exclude_file: Option<std::path::PathBuf>,
    /// Only export observations with id greater than this (use a previous export's max_id); in-place updates and deletes of older ids are not included
    #[arg(long)]
    since_id: Option<i64>,
    /// Only export observations updated on or after this date (YYYY-MM-DD or RFC 3339)
    #[arg(long)]
    since: Option<String>,
    /// Only export observations with this scope (the protocol writes project or global; other stored scopes match verbatim)
    #[arg(long, value_parser = cortexmem::cli::export::parse_export_scope)]
    scope: Option<String>,
    /// Only export observations whose topic_key starts with this prefix
    #[arg(long)]
    topic_prefix: Option<String>,
}

#[derive(Subcommand)]
enum GitSyncAction {
    /// Initialize git sync repository
    Init {
        /// Remote repository to clone (default: create a local repository with no remote)
        #[arg(long)]
        repo: Option<String>,
        /// Directory for the sync repository, remembered for run, status and auto (default: git-sync next to the database)
        #[arg(long)]
        path: Option<std::path::PathBuf>,
    },
    /// Run a single sync cycle: secret scan (aborts before git if secrets are found), pull, import, publish rows changed since the last checkpoint and not yet in any chunk, push.
    /// Topic-key and in-place updates sync too; a higher revision_count wins, then the newer updated_at. Reads never change updated_at, so it only reflects content edits.
    Run {
        /// Project to sync (default: detected from the current directory, aliases applied)
        #[arg(long)]
        project: Option<String>,
        /// Let these rows (e.g. 12,session:3) through the secret gate for this run only; known token formats stay blocked
        #[arg(long, value_delimiter = ',', value_parser = clap::value_parser!(cortexmem::memory::gate::RowRef))]
        allow_ids: Vec<cortexmem::memory::gate::RowRef>,
    },
    /// Show sync status for a project (default: the project detected for the current directory)
    Status {
        /// Project to report (default: detected from the current directory, aliases applied)
        #[arg(long)]
        project: Option<String>,
    },
    /// Run auto-sync on an interval; a failed cycle (database busy, git or network error, secret gate) is printed, recorded for `git-sync status` and retried with exponential backoff capped at one hour, or at the interval when that is longer
    Auto {
        /// Seconds between cycles (at least 1)
        #[arg(long, default_value = "300", value_parser = clap::value_parser!(u64).range(1..))]
        interval: u64,
        /// Project to sync (default: detected from the current directory, aliases applied)
        #[arg(long)]
        project: Option<String>,
    },
}

#[derive(Subcommand)]
enum SecretsAction {
    /// Mark rows a gate flagged as not secret; the allowance ends when the row is edited, and known token formats stay blocked
    Allow {
        /// Rows to allow, e.g. 12 session:3 (space or comma separated)
        #[arg(required = true, value_delimiter = ',', value_parser = clap::value_parser!(cortexmem::memory::gate::RowRef))]
        ids: Vec<cortexmem::memory::gate::RowRef>,
        /// Why the flagged text is not a secret (shown by `secrets list`)
        #[arg(long)]
        reason: Option<String>,
    },
    /// List allowed rows and whether each allowance still matches the row
    List,
    /// Remove allowances so the rows are scanned again
    Revoke {
        /// Rows to revoke, e.g. 12 session:3
        #[arg(required = true, value_delimiter = ',', value_parser = clap::value_parser!(cortexmem::memory::gate::RowRef))]
        ids: Vec<cortexmem::memory::gate::RowRef>,
    },
}

#[derive(Subcommand)]
enum ProjectAction {
    /// List projects with observation and session counts
    List,
    /// Print the project name detected for the current directory
    Detect,
    /// Rename a project everywhere (observations, search index, sessions, prompts)
    Merge {
        /// Project name to retire
        from: String,
        /// Project name that receives every row
        to: String,
        /// Report what would be moved and retired without writing
        #[arg(long)]
        dry_run: bool,
        /// Skip the confirmation prompt
        #[arg(long, conflicts_with = "dry_run")]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum ModelAction {
    /// Download the embedding model
    Download,
    /// Show model status
    Status,
}

const DEFAULT_LOG_FILTER: &str = "warn";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(DEFAULT_LOG_FILTER)),
        )
        .with_ansi(false)
        .init();

    let cli = Cli::parse();

    match cli.command {
        Commands::Mcp => {
            tracing::info!("MCP server starting...");
            cortexmem::mcp::start_mcp_server(&cortexmem::cli::db_path()).await
        }
        Commands::Save {
            title,
            content,
            r#type,
            topic_key,
            concepts,
            facts,
            files,
        } => cortexmem::cli::run_save(title, content, r#type, topic_key, concepts, facts, files),
        Commands::Search {
            query,
            limit,
            r#type,
            project,
        } => cortexmem::cli::run_search(query, limit, r#type, project),
        Commands::Get { id } => cortexmem::cli::run_get(id),
        Commands::Stats => cortexmem::cli::run_stats(),
        Commands::Model { action } => match action {
            ModelAction::Download => cortexmem::cli::run_model_download(),
            ModelAction::Status => cortexmem::cli::run_model_status(),
        },
        Commands::Compact => cortexmem::cli::run_compact(),
        Commands::Export {
            output,
            filters,
            exclude_deleted,
            allow_secrets,
            allow_ids,
        } => cortexmem::cli::export::run_export(
            output,
            filters.exclude_file.as_deref(),
            cortexmem::memory::transfer::ExportOptions {
                projects: filters.project,
                types: filters.types,
                exclude_ids: filters.exclude_ids,
                since_id: filters.since_id,
                since: filters.since,
                scope: filters.scope,
                topic_prefix: filters.topic_prefix,
                exclude_deleted,
                allow_secrets,
                allow_ids,
            },
        ),
        Commands::Import {
            file,
            replace,
            dry_run,
            force,
            yes,
        } => cortexmem::cli::export::run_import(
            file,
            cortexmem::memory::transfer::ImportOptions {
                replace,
                dry_run,
                force,
            },
            yes,
        ),
        Commands::Setup => cortexmem::cli::setup::run_setup(),
        Commands::Delete { id, hard } => cortexmem::cli::run_delete(id, hard),
        Commands::SavePrompt { content, project } => {
            cortexmem::cli::run_save_prompt(content, project)
        }
        Commands::RecentPrompts { project, limit } => {
            cortexmem::cli::run_recent_prompts(project, limit)
        }
        Commands::Serve {
            port,
            host,
            allow_remote,
            cors_origins,
            show_token,
        } => {
            cortexmem::cli::serve::run_serve(cortexmem::cli::serve::ServeOptions {
                host,
                port,
                allow_remote,
                cors_origins,
                show_token,
            })
            .await
        }
        Commands::Tui => {
            let server = std::sync::Arc::new(cortexmem::cli::open_server()?);
            cortexmem::tui::run(server)?;
            Ok(())
        }
        Commands::GitSync { action } => match action {
            GitSyncAction::Init { repo, path } => {
                cortexmem::cli::sync::run_sync_init(repo.as_deref(), path.as_deref())
            }
            GitSyncAction::Run { project, allow_ids } => {
                cortexmem::cli::sync::run_sync(project.as_deref(), &allow_ids)
            }
            GitSyncAction::Status { project } => {
                cortexmem::cli::sync::run_sync_status(project.as_deref())
            }
            GitSyncAction::Auto { interval, project } => {
                cortexmem::cli::sync::run_sync_auto(interval, project.as_deref()).await
            }
        },
        Commands::Doctor { fix } => {
            let server = cortexmem::cli::open_server_for_diagnostics()?;
            let results = cortexmem::cli::doctor::run_checks(&server);
            cortexmem::cli::doctor::print_results(&results);
            if fix {
                println!("\nauto-fix not yet implemented");
            }
            Ok(())
        }
        Commands::AutoTag { all } => cortexmem::cli::run_auto_tag(all),
        Commands::Reindex { missing } => cortexmem::cli::run_reindex(missing),
        Commands::Project { action } => match action {
            ProjectAction::List => cortexmem::cli::project::run_project_list(),
            ProjectAction::Detect => {
                cortexmem::cli::project::run_project_detect();
                Ok(())
            }
            ProjectAction::Merge {
                from,
                to,
                dry_run,
                yes,
            } => cortexmem::cli::project::run_project_merge(
                &from,
                &to,
                cortexmem::cli::project::MergeArgs { dry_run, yes },
            ),
        },
        Commands::Scrub {
            dry_run,
            project,
            ids,
            yes,
        } => cortexmem::cli::scrub::run_scrub(cortexmem::cli::scrub::ScrubArgs {
            dry_run,
            project,
            ids,
            yes,
        }),
        Commands::Secrets { action } => match action {
            SecretsAction::Allow { ids, reason } => {
                cortexmem::cli::secrets::run_secrets_allow(&ids, reason.as_deref())
            }
            SecretsAction::List => cortexmem::cli::secrets::run_secrets_list(),
            SecretsAction::Revoke { ids } => cortexmem::cli::secrets::run_secrets_revoke(&ids),
        },
        #[cfg(feature = "cloud")]
        Commands::Cloud { action } => cortexmem::cli::cloud::run_cloud(action).await,
    }
}

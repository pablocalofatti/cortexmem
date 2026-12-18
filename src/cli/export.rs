use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub use crate::memory::transfer::ExportData;
use crate::memory::transfer::{
    ExportOptions, ImportOptions, ImportReport, check_replace_allowed, parse_exclude_ids,
};

use super::confirm::confirm_destructive;
use super::{open_server, project_aliases};

const DEFAULT_EXPORT_FILE: &str = "cortexmem-export.json";
#[cfg(unix)]
const EXPORT_FILE_MODE: u32 = 0o600;

fn write_private_file(path: &Path, contents: &[u8]) -> Result<()> {
    use std::io::Write;

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(EXPORT_FILE_MODE);
    }
    let mut file = options
        .open(path)
        .with_context(|| format!("Could not write {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(EXPORT_FILE_MODE))?;
    }
    file.write_all(contents)?;
    Ok(())
}

/// Parse `export --scope`: the protocol writes `project` or `global`, but `mem_save` stores any
/// scope text, so every other non-empty value is matched verbatim.
pub fn parse_export_scope(value: &str) -> std::result::Result<String, String> {
    let scope = value.trim();
    if scope.is_empty() {
        return Err("scope must not be empty".to_string());
    }
    Ok(scope.to_string())
}

pub fn run_export(
    output: Option<PathBuf>,
    exclude_file: Option<&Path>,
    mut options: ExportOptions,
) -> Result<()> {
    if let Some(file) = exclude_file {
        let text = std::fs::read_to_string(file)
            .with_context(|| format!("Could not read {}", file.display()))?;
        options.exclude_ids.extend(parse_exclude_ids(&text)?);
    }
    let server = open_server()?;
    let mgr = server.memory_lock();
    if !options.projects.is_empty() {
        let stored: Vec<String> = mgr
            .db()
            .list_projects()?
            .into_iter()
            .map(|p| p.name)
            .collect();
        options.projects = project_aliases().expand_filters(&options.projects, &stored);
    }
    let export = mgr.export_data(&options)?;
    drop(mgr);

    let json = serde_json::to_string_pretty(&export)?;
    let path = output.unwrap_or_else(|| PathBuf::from(DEFAULT_EXPORT_FILE));
    write_private_file(&path, json.as_bytes())?;

    println!(
        "Exported {} sessions and {} observations to {}",
        export.sessions.len(),
        export.observations.len(),
        path.display()
    );
    if let Some(max_id) = export.max_id {
        println!("  next incremental export: --since-id {max_id}");
    }
    Ok(())
}

pub fn run_import(file: PathBuf, options: ImportOptions, assume_yes: bool) -> Result<()> {
    let contents = std::fs::read_to_string(&file)
        .with_context(|| format!("Could not read {}", file.display()))?;
    let data: ExportData = serde_json::from_str(&contents).context("Invalid export file format")?;
    check_replace_allowed(&data, &options)?;

    if options.replace && !options.dry_run && !assume_yes {
        let confirm = confirm_destructive(
            "import --replace",
            "Replace mode will DELETE all existing data, including soft-deleted rows the file does not carry (re-importing an older export can then bring them back), and resets git-sync state so the next git-sync re-imports every chunk. Continue?",
        )?;
        if !confirm {
            println!("Aborted.");
            return Ok(());
        }
    }

    let server = open_server()?;
    let mgr = server.memory_lock();
    let report = mgr.import_data(&data, &options)?;
    println!("{}", format_import_report(&report, &file));
    if let Some(message) = mgr.model_state()?.mismatch_message() {
        println!("  {message}");
    }
    Ok(())
}

pub(crate) fn format_import_report(report: &ImportReport, file: &Path) -> String {
    let (mode, imported) = if report.dry_run {
        (" (dry run)", "would be imported")
    } else {
        ("", "imported")
    };
    let mut lines = vec![format!(
        "Import{mode} from {}: {} observations {imported}, {} skipped (duplicates); {} sessions {imported}, {} skipped.",
        file.display(),
        report.observations_imported,
        report.observations_skipped,
        report.sessions_imported,
        report.sessions_skipped,
    )];
    if report.replaced {
        let replaced = if report.dry_run {
            "  existing data would be replaced."
        } else {
            "  existing data replaced."
        };
        lines.push(replaced.to_string());
    }
    if report.redacted > 0 {
        lines.push(format!("  redacted {} secret(s).", report.redacted));
    }
    for rejection in &report.rejected {
        lines.push(format!(
            "  rejected observation {}: {}",
            rejection.id, rejection.reason
        ));
    }
    if !report.dry_run {
        lines.push(format!("  embedded: {}", report.embedded));
    }
    if report.embed_pending > 0 {
        lines.push(format!(
            "  {} observation(s) not embedded yet; run `cortexmem reindex --missing`.",
            report.embed_pending
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::transfer::ImportRejection;

    #[cfg(unix)]
    #[test]
    fn should_write_export_readable_only_by_owner_even_when_file_existed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("export.json");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        write_private_file(&path, b"{}").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
    }

    #[test]
    fn should_match_scopes_verbatim_without_aliasing_personal_to_global() {
        assert_eq!(parse_export_scope("project").unwrap(), "project");
        assert_eq!(parse_export_scope("global").unwrap(), "global");
        assert_eq!(parse_export_scope("personal").unwrap(), "personal");
    }

    #[test]
    fn should_reject_empty_scope() {
        assert!(parse_export_scope("  ").is_err());
    }

    #[test]
    fn should_tell_user_to_reindex_missing_when_embeddings_are_pending() {
        let report = ImportReport {
            observations_imported: 2,
            embed_pending: 2,
            ..ImportReport::default()
        };

        let text = format_import_report(&report, Path::new("dump.json"));

        assert!(text.contains("2 observations imported"));
        assert!(text.contains("cortexmem reindex --missing"));
    }

    #[test]
    fn should_say_data_would_be_replaced_on_a_replace_dry_run() {
        let report = ImportReport {
            dry_run: true,
            replaced: true,
            ..ImportReport::default()
        };

        let text = format_import_report(&report, Path::new("dump.json"));

        assert!(text.contains("existing data would be replaced."));
        assert!(!text.contains("existing data replaced."));
    }

    #[test]
    fn should_report_would_import_counts_on_a_dry_run() {
        let report = ImportReport {
            dry_run: true,
            replaced: true,
            observations_imported: 3,
            sessions_imported: 1,
            ..ImportReport::default()
        };

        let text = format_import_report(&report, Path::new("dump.json"));

        assert!(text.contains("3 observations would be imported"));
        assert!(text.contains("1 sessions would be imported"));
        assert!(!text.contains("observations imported"));
    }

    #[test]
    fn should_list_rejections_on_dry_run() {
        let report = ImportReport {
            dry_run: true,
            rejected: vec![ImportRejection {
                id: 9,
                reason: "unknown tier 'x'".into(),
            }],
            ..ImportReport::default()
        };

        let text = format_import_report(&report, Path::new("dump.json"));

        assert!(text.contains("(dry run)"));
        assert!(text.contains("rejected observation 9: unknown tier 'x'"));
        assert!(!text.contains("embedded:"));
    }
}

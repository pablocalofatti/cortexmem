use super::confirm::confirm_destructive;
use anyhow::Result;

use crate::memory::gate::RowRef;
use crate::memory::{ScrubOptions, ScrubReport};

pub struct ScrubArgs {
    pub dry_run: bool,
    pub project: Option<String>,
    pub ids: Vec<RowRef>,
    pub yes: bool,
}

fn confirmation_prompt(project: Option<&str>, ids: &[RowRef]) -> String {
    if !ids.is_empty() {
        return format!(
            "Permanently redact every detected secret, including heuristic matches, in rows {} and their sync payloads (cannot be undone; use --dry-run to preview). Continue?",
            join_rows(ids)
        );
    }
    let scope = project.map_or("every project".to_string(), |p| format!("project '{p}'"));
    format!(
        "Permanently redact known token formats in {scope} (cannot be undone; use --dry-run to preview). Continue?"
    )
}

fn join_rows(rows: &[RowRef]) -> String {
    rows.iter()
        .map(RowRef::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn run_scrub(args: ScrubArgs) -> Result<()> {
    let ScrubArgs {
        dry_run,
        project,
        ids,
        yes,
    } = args;
    if !dry_run && !yes {
        let prompt = confirmation_prompt(project.as_deref(), &ids);
        if !confirm_destructive("scrub", &prompt)? {
            println!("Aborted.");
            return Ok(());
        }
    }
    let server = super::open_server()?;
    let report = server.call_scrub(&ScrubOptions {
        dry_run,
        project,
        ids,
    })?;
    println!("{}", format_scrub_report(&report));
    Ok(())
}

const PURGE_DONE: &str =
    "  WAL checkpointed and database vacuumed: the old text is gone from the database files.";
const PURGE_INCOMPLETE: &str = "  WARNING: the WAL could not be fully checkpointed or vacuumed because another process has the database open, so the old text may still sit in the -wal file or free pages; stop every cortexmem process (MCP server in your agent, `serve`, `git-sync auto`) and run `cortexmem scrub` again.";

fn purge_line(purged: bool) -> &'static str {
    if purged { PURGE_DONE } else { PURGE_INCOMPLETE }
}

fn missing_line(report: &ScrubReport) -> Option<String> {
    (!report.missing.is_empty()).then(|| format!("  not found: {}", join_rows(&report.missing)))
}

pub(crate) fn format_scrub_report(report: &ScrubReport) -> String {
    let mode = if report.dry_run { " (dry run)" } else { "" };
    if report.rows_changed() == 0 {
        let mut lines = vec![format!("Scrub{mode}: no secrets found.")];
        lines.extend(missing_line(report));
        if !report.dry_run {
            lines.push(purge_line(report.purged).to_string());
        }
        return lines.join("\n");
    }

    let verb = if report.dry_run {
        "would redact"
    } else {
        "redacted"
    };
    let ids = report
        .observation_ids
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let mut lines = vec![
        format!(
            "Scrub{mode}: {verb} {} secret(s) in {} row(s).",
            report.redactions,
            report.rows_changed()
        ),
        format!("  observations: {} [{ids}]", report.observation_ids.len()),
        format!("  prompts: {}", report.prompts),
        format!("  search feedback: {}", report.feedback),
        format!("  sessions (summary or directory): {}", report.sessions),
        format!("  sync payloads: {}", report.mutations),
    ];
    lines.extend(missing_line(report));
    if report.dry_run {
        lines.push("  matches (values masked):".to_string());
        for f in &report.findings {
            lines.push(format!(
                "  {} {} {}: {}",
                f.source,
                f.id,
                f.kind.label(),
                f.context
            ));
            lines.push(format!("      was: {}", f.masked_original));
        }
    } else {
        lines.push(format!("  re-embedded: {}", report.reembedded));
        lines.push(purge_line(report.purged).to_string());
        lines.push(
            "  secrets already pushed to git-sync or the cloud stay in their history; rotate them."
                .to_string(),
        );
    }
    if report.reindex_required {
        lines.push(
            "  embeddings were dropped for some rows; run `cortexmem reindex --missing` to rebuild them."
                .to_string(),
        );
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::ScrubFinding;
    use crate::memory::redact::SecretKind;

    #[test]
    fn should_say_no_secrets_when_report_is_empty() {
        let report = ScrubReport {
            dry_run: true,
            ..ScrubReport::default()
        };

        assert_eq!(
            format_scrub_report(&report),
            "Scrub (dry run): no secrets found."
        );
    }

    #[test]
    fn should_print_each_masked_finding_when_dry_run() {
        let report = ScrubReport {
            dry_run: true,
            observation_ids: vec![148],
            redactions: 1,
            findings: vec![ScrubFinding {
                source: "observation",
                id: 148,
                kind: SecretKind::Assignment,
                context: "export PGPASSWORD=[REDACTED:secret_assignment] && psql".into(),
                masked_original: "export PGPASSWORD=F********** && psql".into(),
            }],
            ..ScrubReport::default()
        };

        let output = format_scrub_report(&report);

        assert!(output.contains(
            "  observation 148 secret_assignment: export PGPASSWORD=[REDACTED:secret_assignment] && psql\n      was: export PGPASSWORD=F********** && psql"
        ));
    }

    #[test]
    fn should_list_rows_that_were_not_found() {
        let report = ScrubReport {
            dry_run: true,
            missing: vec![RowRef::Observation(99), RowRef::Session(7)],
            ..ScrubReport::default()
        };

        let output = format_scrub_report(&report);

        assert!(output.contains("no secrets found"));
        assert!(output.contains("not found: 99, session:7"));
    }

    #[test]
    fn should_warn_that_targeted_scrub_includes_heuristic_matches() {
        let prompt = confirmation_prompt(None, &[RowRef::Observation(12)]);

        assert!(prompt.contains("heuristic matches"));
        assert!(prompt.contains("rows 12"));
    }

    #[test]
    fn should_tell_user_to_stop_processes_when_purge_is_incomplete() {
        let report = ScrubReport {
            observation_ids: vec![1],
            redactions: 1,
            purged: false,
            ..ScrubReport::default()
        };

        let output = format_scrub_report(&report);

        assert!(output.contains("stop every cortexmem process"));
    }

    #[test]
    fn should_confirm_purge_when_vacuum_completed() {
        let report = ScrubReport {
            purged: true,
            ..ScrubReport::default()
        };

        let output = format_scrub_report(&report);

        assert!(output.contains("no secrets found"));
        assert!(output.contains("database vacuumed"));
    }

    #[test]
    fn should_label_session_count_as_summary_or_directory() {
        let report = ScrubReport {
            sessions: 1,
            redactions: 1,
            ..ScrubReport::default()
        };

        let output = format_scrub_report(&report);

        assert!(output.contains("sessions (summary or directory): 1"));
    }

    #[test]
    fn should_list_observation_ids_and_reindex_hint() {
        let report = ScrubReport {
            observation_ids: vec![148, 200],
            prompts: 1,
            redactions: 4,
            reindex_required: true,
            ..ScrubReport::default()
        };

        let output = format_scrub_report(&report);

        assert!(output.contains("redacted 4 secret(s) in 3 row(s)"));
        assert!(output.contains("observations: 2 [148, 200]"));
        assert!(output.contains("cortexmem reindex --missing"));
        assert!(output.contains("rotate them"));
    }
}

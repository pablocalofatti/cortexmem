use anyhow::Result;

use crate::db::{ProjectMergeOutcome, ProjectSummary};
use crate::sync::git::validate_project_name;

use super::confirm::confirm_destructive;
use super::{detect_project, open_server};

pub fn run_project_detect() {
    println!("{}", detect_project());
}

pub fn run_project_list() -> Result<()> {
    let server = open_server()?;
    let projects = server.memory_lock().db().list_projects()?;
    println!("{}", format_project_list(&projects));
    Ok(())
}

pub struct MergeArgs {
    pub dry_run: bool,
    pub yes: bool,
}

pub fn run_project_merge(from: &str, to: &str, args: MergeArgs) -> Result<()> {
    let server = open_server()?;
    let exists = server
        .memory_lock()
        .db()
        .list_projects()?
        .iter()
        .any(|p| p.name == from);
    if !exists {
        println!(
            "{}",
            format_merge_outcome(from, to, &ProjectMergeOutcome::default(), false)
        );
        return Ok(());
    }
    if let Some(warning) = merge_target_warning(to) {
        eprintln!("warning: {warning}");
    }
    if args.dry_run {
        let outcome = server.memory_lock().db().preview_project_merge(from, to)?;
        println!("{}", format_merge_outcome(from, to, &outcome, true));
        return Ok(());
    }
    if !args.yes {
        let confirm = confirm_destructive(
            "project merge",
            &format!("Move all observations, sessions and prompts from '{from}' to '{to}'?"),
        )?;
        if !confirm {
            println!("Aborted.");
            return Ok(());
        }
    }
    let outcome = server.memory_lock().db().merge_project(from, to)?;
    println!("{}", format_merge_outcome(from, to, &outcome, false));
    Ok(())
}

pub(crate) fn merge_target_warning(to: &str) -> Option<String> {
    validate_project_name(to).err().map(|_| {
        format!(
            "'{to}' is not a valid git-sync project name (use ASCII letters, digits, '.', '_' or '-'); git-sync will refuse it"
        )
    })
}

pub(crate) fn format_project_list(projects: &[ProjectSummary]) -> String {
    if projects.is_empty() {
        return "No projects found.".to_string();
    }
    projects
        .iter()
        .map(|p| {
            format!(
                "{}  observations={} sessions={}",
                p.name, p.observations, p.sessions
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn format_merge_outcome(
    from: &str,
    to: &str,
    outcome: &ProjectMergeOutcome,
    dry_run: bool,
) -> String {
    if *outcome == ProjectMergeOutcome::default() {
        return format!("No rows found for project '{from}'; nothing merged.");
    }
    let (merge_verb, retire_verb) = if dry_run {
        ("Would merge", "Would retire")
    } else {
        ("Merged", "Retired")
    };
    let merged = format!(
        "{merge_verb} '{from}' into '{to}': {} observations, {} sessions, {} prompts.",
        outcome.observations, outcome.sessions, outcome.prompts
    );
    if outcome.topic_key_conflicts == 0 {
        return merged;
    }
    format!(
        "{merged} {retire_verb} {} older observations sharing a topic_key (newest kept).",
        outcome.topic_key_conflicts
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_warn_when_merge_target_is_not_a_valid_sync_name() {
        let warning = merge_target_warning("my project");

        assert!(warning.is_some_and(|w| w.contains("git-sync will refuse it")));
    }

    #[test]
    fn should_not_warn_when_merge_target_is_a_valid_sync_name() {
        assert_eq!(merge_target_warning("legal_contracts_api"), None);
    }

    #[test]
    fn should_report_nothing_merged_when_source_project_is_empty() {
        let text = format_merge_outcome("typo", "real", &ProjectMergeOutcome::default(), false);

        assert!(text.contains("nothing merged"));
    }

    #[test]
    fn should_report_retired_topic_key_conflicts_when_present() {
        let outcome = ProjectMergeOutcome {
            observations: 2,
            topic_key_conflicts: 1,
            ..ProjectMergeOutcome::default()
        };

        let text = format_merge_outcome("wt", "main", &outcome, false);

        assert!(text.contains("Retired 1 older observations sharing a topic_key"));
    }

    #[test]
    fn should_describe_dry_run_merge_in_conditional_tense() {
        let outcome = ProjectMergeOutcome {
            observations: 1,
            topic_key_conflicts: 1,
            ..ProjectMergeOutcome::default()
        };

        let text = format_merge_outcome("proj", "other", &outcome, true);

        assert!(text.starts_with("Would merge 'proj' into 'other': 1 observations"));
        assert!(text.contains("Would retire 1 older observations"));
        assert!(!text.contains("Merged"));
    }

    #[test]
    fn should_print_counts_per_project() {
        let projects = [ProjectSummary {
            name: "legal_contracts_api".into(),
            observations: 12,
            sessions: 3,
        }];

        let text = format_project_list(&projects);

        assert_eq!(text, "legal_contracts_api  observations=12 sessions=3");
    }
}

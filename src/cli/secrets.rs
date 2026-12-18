use anyhow::Result;

use super::open_server;
use crate::memory::allowlist::{AllowOutcome, AllowanceEntry, AllowanceStatus};
use crate::memory::gate::RowRef;

fn join_rows(rows: &[RowRef]) -> String {
    rows.iter()
        .map(RowRef::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn format_allow_outcome(outcome: &AllowOutcome) -> String {
    let mut lines = Vec::new();
    if !outcome.allowed.is_empty() {
        lines.push(format!(
            "Allowed through the secret gates: {} (until the row changes).",
            join_rows(&outcome.allowed)
        ));
    }
    if !outcome.still_blocked.is_empty() {
        lines.push(format!(
            "  still blocked: {} hold a known token format; scrub them with `cortexmem scrub --ids` and rotate the credential.",
            join_rows(&outcome.still_blocked)
        ));
    }
    if !outcome.missing.is_empty() {
        lines.push(format!("  not found: {}", join_rows(&outcome.missing)));
    }
    if lines.is_empty() {
        lines.push("Nothing allowed.".to_string());
    }
    lines.join("\n")
}

fn status_label(status: AllowanceStatus) -> &'static str {
    match status {
        AllowanceStatus::Current => "active",
        AllowanceStatus::Stale => "stale: row changed since it was allowed, so it is scanned again",
        AllowanceStatus::RowMissing => "row no longer exists",
    }
}

pub(crate) fn format_allowances(entries: &[AllowanceEntry]) -> String {
    if entries.is_empty() {
        return "No rows are allowed through the secret gates.".to_string();
    }
    entries
        .iter()
        .map(|e| {
            let reason = e
                .reason
                .as_deref()
                .map(|r| format!(" — {r}"))
                .unwrap_or_default();
            format!(
                "{} ({}, allowed {}){reason}",
                e.row,
                status_label(e.status),
                e.created_at
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn run_secrets_allow(rows: &[RowRef], reason: Option<&str>) -> Result<()> {
    let server = open_server()?;
    let outcome = server.memory_lock().allow_secret_rows(rows, reason)?;
    println!("{}", format_allow_outcome(&outcome));
    Ok(())
}

pub fn run_secrets_list() -> Result<()> {
    let server = open_server()?;
    let entries = server.memory_lock().list_secret_allowances()?;
    println!("{}", format_allowances(&entries));
    Ok(())
}

pub fn run_secrets_revoke(rows: &[RowRef]) -> Result<()> {
    let server = open_server()?;
    let revoked = server.memory_lock().revoke_secret_rows(rows)?;
    if revoked.is_empty() {
        println!("No matching allowance.");
    } else {
        println!("Revoked: {}", join_rows(&revoked));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_tell_user_that_token_formats_stay_blocked() {
        let outcome = AllowOutcome {
            allowed: vec![RowRef::Observation(3), RowRef::Session(2)],
            still_blocked: vec![RowRef::Observation(3)],
            missing: vec![RowRef::Observation(9)],
        };

        let text = format_allow_outcome(&outcome);

        assert!(text.contains("Allowed through the secret gates: 3, session:2"));
        assert!(text.contains("still blocked: 3 hold a known token format"));
        assert!(text.contains("not found: 9"));
    }

    #[test]
    fn should_mark_stale_allowances_in_the_list() {
        let entries = [AllowanceEntry {
            row: RowRef::Observation(5),
            reason: Some("docs example".into()),
            created_at: "2026-12-17 10:00:00".into(),
            status: AllowanceStatus::Stale,
        }];

        let text = format_allowances(&entries);

        assert!(text.starts_with("5 (stale: row changed"));
        assert!(text.ends_with("— docs example"));
    }
}

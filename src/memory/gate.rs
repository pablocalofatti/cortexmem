use std::collections::BTreeSet;
use std::fmt;

use super::detect::Detector;
use super::redact::{RedactionFinding, SecretKind};
use crate::db::{Observation, Session, SyncMutation};

const OBSERVATION_ENTITY: &str = "observation";
const SESSION_PREFIX: &str = "session:";

/// A row a gate finding points at, written `12` for an observation and `session:3` for a
/// session in gate output and on the `--ids` / `--allow-ids` command lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RowRef {
    Observation(i64),
    Session(i64),
}

impl fmt::Display for RowRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Observation(id) => write!(f, "{id}"),
            Self::Session(id) => write!(f, "{SESSION_PREFIX}{id}"),
        }
    }
}

impl std::str::FromStr for RowRef {
    type Err = String;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let trimmed = input.trim();
        let (session, digits) = match trimmed.strip_prefix(SESSION_PREFIX) {
            Some(rest) => (true, rest),
            None => (false, trimmed),
        };
        let id: i64 = digits.parse().map_err(|_| {
            format!("invalid row '{input}': expected an observation id like 12 or session:3")
        })?;
        Ok(if session {
            Self::Session(id)
        } else {
            Self::Observation(id)
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateFinding {
    /// `None` for a sync mutation that does not belong to an observation.
    pub row: Option<RowRef>,
    pub mutation_seq: Option<i64>,
    pub field: String,
    pub kind: SecretKind,
    pub hard: bool,
    pub context: String,
}

impl GateFinding {
    fn describe(&self) -> String {
        let row = match (self.row, self.mutation_seq) {
            (Some(RowRef::Observation(id)), None) => format!("observation {id}"),
            (Some(RowRef::Session(id)), _) => format!("session {id}"),
            (Some(RowRef::Observation(id)), Some(seq)) => {
                format!("observation {id} (sync mutation {seq})")
            }
            (None, Some(seq)) => format!("sync mutation {seq}"),
            (None, None) => "row".to_string(),
        };
        let tier = if self.hard {
            ", known token format"
        } else {
            ""
        };
        format!(
            "  {row} {} [{}{tier}]: {}",
            self.field,
            self.kind.label(),
            self.context
        )
    }
}

/// What the refusing gate guards; picks the escape hatches listed in the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateAction {
    Export,
    GitSync,
    CloudPush,
}

impl GateAction {
    fn verb(self) -> &'static str {
        match self {
            Self::Export => "export",
            Self::GitSync => "git-sync",
            Self::CloudPush => "push to the cloud",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GateReport {
    pub findings: Vec<GateFinding>,
}

impl GateReport {
    pub fn is_clean(&self) -> bool {
        self.findings.is_empty()
    }

    fn ids_where(&self, pick: impl Fn(&RowRef) -> Option<i64>) -> Vec<i64> {
        self.findings
            .iter()
            .filter_map(|f| f.row.as_ref().and_then(&pick))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub fn observation_ids(&self) -> Vec<i64> {
        self.ids_where(|row| match row {
            RowRef::Observation(id) => Some(*id),
            RowRef::Session(_) => None,
        })
    }

    pub fn session_ids(&self) -> Vec<i64> {
        self.ids_where(|row| match row {
            RowRef::Session(id) => Some(*id),
            RowRef::Observation(_) => None,
        })
    }

    pub fn mutation_seqs(&self) -> Vec<i64> {
        self.findings
            .iter()
            .filter_map(|f| f.mutation_seq)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub fn rows(&self) -> Vec<RowRef> {
        self.findings
            .iter()
            .filter_map(|f| f.row)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// Rows whose every finding is a heuristic, so an allowance can let them through.
    pub fn allowable_rows(&self) -> Vec<RowRef> {
        let hard: BTreeSet<RowRef> = self
            .findings
            .iter()
            .filter(|f| f.hard)
            .filter_map(|f| f.row)
            .collect();
        self.rows()
            .into_iter()
            .filter(|row| !hard.contains(row))
            .collect()
    }

    fn hard_rows(&self) -> Vec<RowRef> {
        let all = self.rows();
        let allowable: BTreeSet<RowRef> = self.allowable_rows().into_iter().collect();
        all.into_iter().filter(|r| !allowable.contains(r)).collect()
    }

    pub fn refusal(&self, action: GateAction) -> String {
        let mut lines = vec![format!(
            "refusing to {}: possible secrets found ({} finding(s), values masked):",
            action.verb(),
            self.findings.len()
        )];
        lines.extend(self.findings.iter().map(GateFinding::describe));
        lines.extend(next_steps(self, action));
        lines.join("\n")
    }
}

fn join_rows(rows: &[RowRef]) -> String {
    rows.iter()
        .map(RowRef::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

fn next_steps(report: &GateReport, action: GateAction) -> Vec<String> {
    let rows = report.rows();
    let mut lines = vec!["next steps:".to_string()];
    if rows.is_empty() {
        lines.push("  redact them:   cortexmem scrub".to_string());
    } else {
        let ids = join_rows(&rows);
        lines.push(format!(
            "  preview:       cortexmem scrub --ids {ids} --dry-run"
        ));
        lines.push(format!("  redact them:   cortexmem scrub --ids {ids}"));
    }
    let allowable = report.allowable_rows();
    if !allowable.is_empty() {
        let ids = allowable
            .iter()
            .map(RowRef::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        lines.push(format!(
            "  not a secret:  cortexmem secrets allow {ids} --reason \"<why>\"  (checked again when the row changes)"
        ));
        if matches!(action, GateAction::Export | GateAction::GitSync) {
            lines.push(format!(
                "  this run only: --allow-ids {}",
                join_rows(&allowable)
            ));
        }
    }
    if action == GateAction::Export {
        lines.push("  export anyway: --allow-secrets".to_string());
    }
    let hard = report.hard_rows();
    if !hard.is_empty() {
        let scope = match action {
            GateAction::Export => {
                " by an allowance (only a local export with --allow-secrets skips them)"
            }
            GateAction::GitSync | GateAction::CloudPush => "",
        };
        lines.push(format!(
            "known token formats in {} cannot be allowed{scope}: scrub them and rotate the credential.",
            join_rows(&hard)
        ));
    }
    lines
}

/// Rows the caller lets through a gate. A soft (heuristic) finding on an allowed row is
/// dropped; a hard (tier-1) finding is always kept.
pub trait Allowance {
    fn allows_observation(&self, obs: &Observation) -> bool;
    fn allows_session(&self, session: &Session) -> bool;

    /// The live observation `id` while its persistent allowance still matches it. The cloud
    /// gate uses it to let older unacked revisions of an allowed row through.
    fn allowed_live_observation(&self, _id: i64) -> Option<&Observation> {
        None
    }
}

pub struct NoAllowance;

impl Allowance for NoAllowance {
    fn allows_observation(&self, _: &Observation) -> bool {
        false
    }

    fn allows_session(&self, _: &Session) -> bool {
        false
    }
}

struct Scan<'a> {
    detector: &'a Detector,
    findings: Vec<GateFinding>,
}

impl Scan<'_> {
    fn text(
        &mut self,
        row: Option<RowRef>,
        seq: Option<i64>,
        field: &str,
        text: &str,
        allowed: bool,
    ) {
        self.push(row, seq, field, self.detector.detect(text), allowed);
    }

    fn push(
        &mut self,
        row: Option<RowRef>,
        mutation_seq: Option<i64>,
        field: &str,
        found: Vec<RedactionFinding>,
        allowed: bool,
    ) {
        self.findings
            .extend(
                found
                    .into_iter()
                    .filter(|f| f.hard || !allowed)
                    .map(|f| GateFinding {
                        row,
                        mutation_seq,
                        field: field.to_string(),
                        kind: f.kind,
                        hard: f.hard,
                        context: f.context,
                    }),
            );
    }

    fn observation(&mut self, obs: &Observation, allowed: bool) {
        let row = Some(RowRef::Observation(obs.id));
        for (field, text) in observation_fields(obs) {
            self.text(row, None, field, text, allowed);
        }
    }
}

pub(crate) fn observation_fields(obs: &Observation) -> Vec<(&'static str, &str)> {
    let mut fields = vec![
        ("title", obs.title.as_str()),
        ("content", obs.content.as_str()),
        ("type", obs.obs_type.as_str()),
        ("scope", obs.scope.as_str()),
    ];
    if let Some(topic_key) = obs.topic_key.as_deref() {
        fields.push(("topic_key", topic_key));
    }
    for (field, list) in [
        ("concepts", &obs.concepts),
        ("facts", &obs.facts),
        ("files", &obs.files),
    ] {
        fields.extend(list.iter().flatten().map(|item| (field, item.as_str())));
    }
    fields
}

pub fn scan_rows(
    detector: &Detector,
    sessions: &[Session],
    observations: &[Observation],
    allowance: &dyn Allowance,
) -> GateReport {
    let mut scan = Scan {
        detector,
        findings: Vec::new(),
    };
    for obs in observations {
        scan.observation(obs, allowance.allows_observation(obs));
    }
    for session in sessions {
        let row = Some(RowRef::Session(session.id));
        let allowed = allowance.allows_session(session);
        scan.text(row, None, "directory", &session.directory, allowed);
        if let Some(summary) = session.summary.as_deref() {
            scan.text(row, None, "summary", summary, allowed);
        }
    }
    GateReport {
        findings: scan.findings,
    }
}

fn mutation_row(mutation: &SyncMutation) -> Option<RowRef> {
    (mutation.entity == OBSERVATION_ENTITY)
        .then(|| mutation.entity_key.parse().ok().map(RowRef::Observation))
        .flatten()
}

fn scan_mutation(scan: &mut Scan<'_>, mutation: &SyncMutation, allowance: &dyn Allowance) {
    let row = mutation_row(mutation);
    let seq = Some(mutation.seq);
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&mutation.payload) else {
        scan.text(row, seq, "payload", &mutation.payload, false);
        return;
    };
    let allows_this_revision = row.is_some()
        && serde_json::from_value::<Observation>(value.clone())
            .is_ok_and(|obs| allowance.allows_observation(&obs));
    let allowed = allows_this_revision
        || is_older_revision_of_allowed_row(scan.detector, row, &value, allowance);
    let Some(map) = value.as_object() else {
        let found = scan.detector.redact_json_with_findings(&value).1;
        scan.push(row, seq, "payload", found, allowed);
        return;
    };
    for (field, field_value) in map {
        let found = scan.detector.redact_json_with_findings(field_value).1;
        scan.push(row, seq, field, found, allowed);
    }
}

fn json_soft_values<'a>(
    detector: &Detector,
    value: &'a serde_json::Value,
    out: &mut BTreeSet<&'a str>,
) {
    match value {
        serde_json::Value::String(text) => out.extend(detector.soft_values(text)),
        serde_json::Value::Array(items) => {
            for item in items {
                json_soft_values(detector, item, out);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values() {
                json_soft_values(detector, item, out);
            }
        }
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {}
    }
}

/// An unacked payload of an allowed row passes when the allowance still matches the live row
/// and every heuristic value in the payload is also in the live row the user allowed.
fn is_older_revision_of_allowed_row(
    detector: &Detector,
    row: Option<RowRef>,
    payload: &serde_json::Value,
    allowance: &dyn Allowance,
) -> bool {
    let Some(RowRef::Observation(id)) = row else {
        return false;
    };
    let Some(live) = allowance.allowed_live_observation(id) else {
        return false;
    };
    let allowed: BTreeSet<&str> = observation_fields(live)
        .into_iter()
        .flat_map(|(_, text)| detector.soft_values(text))
        .collect();
    let mut found = BTreeSet::new();
    json_soft_values(detector, payload, &mut found);
    found.is_subset(&allowed)
}

pub fn scan_mutations(
    detector: &Detector,
    mutations: &[SyncMutation],
    allowance: &dyn Allowance,
) -> GateReport {
    let mut scan = Scan {
        detector,
        findings: Vec::new(),
    };
    for mutation in mutations {
        scan_mutation(&mut scan, mutation, allowance);
    }
    GateReport {
        findings: scan.findings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(row: RowRef, hard: bool) -> GateFinding {
        GateFinding {
            row: Some(row),
            mutation_seq: None,
            field: "content".into(),
            kind: if hard {
                SecretKind::AwsAccessKey
            } else {
                SecretKind::Assignment
            },
            hard,
            context: "password=[REDACTED:secret_assignment]".into(),
        }
    }

    #[test]
    fn should_parse_and_print_row_refs() {
        assert_eq!("12".parse::<RowRef>(), Ok(RowRef::Observation(12)));
        assert_eq!("session:3".parse::<RowRef>(), Ok(RowRef::Session(3)));
        assert!("abc".parse::<RowRef>().is_err());
        assert_eq!(RowRef::Session(3).to_string(), "session:3");
    }

    #[test]
    fn should_list_each_finding_and_the_scrub_and_allow_commands() {
        let report = GateReport {
            findings: vec![
                finding(RowRef::Observation(12), false),
                finding(RowRef::Session(4), false),
            ],
        };

        let text = report.refusal(GateAction::Export);

        assert!(text.contains("observation 12 content [secret_assignment]: password=[REDACTED"));
        assert!(text.contains("cortexmem scrub --ids 12,session:4 --dry-run"));
        assert!(text.contains("cortexmem secrets allow 12 session:4 --reason"));
        assert!(text.contains("--allow-ids 12,session:4"));
        assert!(text.contains("--allow-secrets"));
    }

    #[test]
    fn should_not_offer_allowances_for_known_token_formats() {
        let report = GateReport {
            findings: vec![
                finding(RowRef::Observation(7), true),
                finding(RowRef::Observation(8), false),
            ],
        };

        let text = report.refusal(GateAction::CloudPush);

        assert!(text.contains("secrets allow 8 --reason"));
        assert!(!text.contains("secrets allow 7"));
        assert!(text.contains("known token formats in 7 cannot be allowed"));
        assert!(!text.contains("--allow-ids"));
        assert!(!text.contains("--allow-secrets"));
    }
}

use std::collections::{BTreeSet, HashSet};

use anyhow::Result;

use super::autotag::{is_secret_word, secret_words};
use super::detect::Detector;
use super::gate::RowRef;
use super::redact::engine::{MARKER_PREFIX, mask_secret, redact_json_with};
use super::redact::{Redaction, RedactionFinding, Redactor, SecretKind};
use crate::db::{
    Database, Observation, ObservationScrub, ScrubPlan, TextRow, compute_content_hash,
};

#[derive(Debug, Clone, Default)]
pub struct ScrubOptions {
    pub dry_run: bool,
    pub project: Option<String>,
    /// Rows to scrub with the gate heuristics as well as the tier-1 formats. When set,
    /// `project` is ignored and only these rows (and their sync payloads) are touched.
    pub ids: Vec<RowRef>,
}

const SOURCE_OBSERVATION: &str = "observation";
const SOURCE_PROMPT: &str = "prompt";
const SOURCE_FEEDBACK: &str = "feedback";
const SOURCE_SESSION: &str = "session";
const SOURCE_SESSION_DIRECTORY: &str = "session_directory";
const SOURCE_MUTATION: &str = "mutation";
const CONTENT_FIELD: &str = "content";
const CONTENT_HASH_FIELD: &str = "content_hash";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrubFinding {
    pub source: &'static str,
    pub id: i64,
    pub kind: SecretKind,
    pub context: String,
    pub masked_original: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScrubReport {
    pub dry_run: bool,
    pub observation_ids: Vec<i64>,
    pub prompts: usize,
    pub feedback: usize,
    pub sessions: usize,
    pub mutations: usize,
    pub redactions: usize,
    pub findings: Vec<ScrubFinding>,
    pub missing: Vec<RowRef>,
    pub reembedded: usize,
    pub reindex_required: bool,
    pub purged: bool,
}

impl ScrubReport {
    pub fn rows_changed(&self) -> usize {
        self.observation_ids.len() + self.prompts + self.feedback + self.sessions + self.mutations
    }
}

type RedactFn<'a> = &'a dyn Fn(&str) -> Redaction;
type SecretWordsFn<'a> = &'a dyn Fn(&Observation) -> Vec<String>;

fn no_secret_words(_: &Observation) -> Vec<String> {
    Vec::new()
}

fn observation_texts(obs: &Observation) -> Vec<&str> {
    let lists = [&obs.facts, &obs.files]
        .into_iter()
        .flatten()
        .flat_map(|items| items.iter().map(String::as_str));
    [obs.title.as_str(), obs.content.as_str(), obs.scope.as_str()]
        .into_iter()
        .chain(obs.topic_key.as_deref())
        .chain(lists)
        .collect()
}

fn detected_secret_words(detector: &Detector, obs: &Observation) -> Vec<String> {
    observation_texts(obs)
        .into_iter()
        .flat_map(|text| secret_words(detector, text))
        .collect()
}

/// Drops every concept that repeats a word of a detected secret: a bare concept carries no
/// key, so no gate would flag it once the secret itself is redacted.
fn drop_secret_concepts(
    concepts: &[String],
    secret_words: &[String],
    findings: &mut Vec<RedactionFinding>,
) -> Vec<String> {
    concepts
        .iter()
        .filter(|concept| {
            let leaks = is_secret_word(concept, secret_words);
            if leaks {
                let marker = format!("{MARKER_PREFIX}{}]", SecretKind::Assignment.label());
                findings.push(RedactionFinding {
                    kind: SecretKind::Assignment,
                    hard: false,
                    context: format!("concept {marker} removed"),
                    masked_original: format!("concept {}", mask_secret(concept)),
                });
            }
            !leaks
        })
        .cloned()
        .collect()
}

fn scrub_observation(
    redact: RedactFn<'_>,
    secret_words: &[String],
    obs: &Observation,
) -> Option<(ObservationScrub, Vec<RedactionFinding>)> {
    let mut findings = Vec::new();
    let kept_concepts = obs
        .concepts
        .as_deref()
        .map(|concepts| drop_secret_concepts(concepts, secret_words, &mut findings));
    let topic_key = obs
        .topic_key
        .as_deref()
        .map(|t| take_text(redact(t), &mut findings));
    let obs_type = take_text(redact(&obs.obs_type), &mut findings);
    let scope = take_text(redact(&obs.scope), &mut findings);
    let title = take_text(redact(&obs.title), &mut findings);
    let content = take_text(redact(&obs.content), &mut findings);
    let concepts = redact_optional_list(redact, kept_concepts.as_deref(), &mut findings);
    let facts = redact_optional_list(redact, obs.facts.as_deref(), &mut findings);
    let files = redact_optional_list(redact, obs.files.as_deref(), &mut findings);
    if findings.is_empty() {
        return None;
    }
    let scrubbed = ObservationScrub {
        id: obs.id,
        topic_key,
        obs_type,
        scope,
        title,
        content,
        concepts,
        facts,
        files,
    };
    Some((scrubbed, findings))
}

fn plan_observations(
    redact: RedactFn<'_>,
    secret_words_of: SecretWordsFn<'_>,
    observations: Vec<Observation>,
    plan: &mut ScrubPlan,
    report: &mut ScrubReport,
) {
    for obs in observations {
        let words = secret_words_of(&obs);
        let Some((scrubbed, findings)) = scrub_observation(redact, &words, &obs) else {
            continue;
        };
        record(report, SOURCE_OBSERVATION, obs.id, findings);
        report.observation_ids.push(obs.id);
        plan.observations.push(scrubbed);
    }
}

fn finish_counts(plan: &ScrubPlan, report: &mut ScrubReport) {
    report.prompts = plan.prompts.len();
    report.feedback = plan.feedback.len();
    report.sessions = plan
        .sessions
        .iter()
        .chain(&plan.session_directories)
        .map(|row| row.id)
        .collect::<BTreeSet<_>>()
        .len();
    report.mutations = plan.mutations.len();
}

/// Tier-1 scrub of every stored text, optionally limited to `projects`.
pub(super) fn build_plan(
    db: &Database,
    redactor: &Redactor,
    projects: Option<&[String]>,
) -> Result<(ScrubPlan, ScrubReport)> {
    let redact = |text: &str| redactor.redact_always(text);
    let mut plan = ScrubPlan::default();
    let mut report = ScrubReport::default();

    plan_observations(
        &redact,
        &no_secret_words,
        db.list_observations_for_scrub(projects)?,
        &mut plan,
        &mut report,
    );
    let prompts = db
        .list_prompts_for_scrub(projects)?
        .into_iter()
        .map(|p| TextRow {
            id: p.id,
            text: p.content,
        })
        .collect();
    plan.prompts = redact_rows(&redact, prompts, SOURCE_PROMPT, &mut report);
    plan.feedback = redact_rows(
        &redact,
        db.list_feedback_for_scrub(projects)?,
        SOURCE_FEEDBACK,
        &mut report,
    );
    plan.sessions = redact_rows(
        &redact,
        db.list_session_summaries_for_scrub(projects)?,
        SOURCE_SESSION,
        &mut report,
    );
    plan.session_directories = redact_rows(
        &redact,
        db.list_session_directories_for_scrub(projects)?,
        SOURCE_SESSION_DIRECTORY,
        &mut report,
    );
    plan.mutations = redact_payloads(
        &redact,
        db.list_mutation_payloads_for_scrub(projects)?,
        &mut report,
    );
    finish_counts(&plan, &mut report);
    Ok((plan, report))
}

fn split_rows(rows: &[RowRef]) -> (Vec<i64>, Vec<i64>) {
    let mut observations = BTreeSet::new();
    let mut sessions = BTreeSet::new();
    for row in rows {
        match row {
            RowRef::Observation(id) => observations.insert(*id),
            RowRef::Session(id) => sessions.insert(*id),
        };
    }
    (
        observations.into_iter().collect(),
        sessions.into_iter().collect(),
    )
}

fn missing_rows(
    db: &Database,
    observation_ids: &[i64],
    session_ids: &[i64],
    found_observations: &[Observation],
) -> Result<Vec<RowRef>> {
    let found: HashSet<i64> = found_observations.iter().map(|o| o.id).collect();
    let mut missing: Vec<RowRef> = observation_ids
        .iter()
        .filter(|id| !found.contains(id))
        .map(|id| RowRef::Observation(*id))
        .collect();
    for id in session_ids {
        if db.get_session(*id)?.is_none() {
            missing.push(RowRef::Session(*id));
        }
    }
    Ok(missing)
}

/// Tier-1 and tier-2 scrub of the given rows only: the observations, their sync payloads and
/// the sessions' summary and directory.
pub(super) fn build_targeted_plan(
    db: &Database,
    detector: &Detector,
    rows: &[RowRef],
) -> Result<(ScrubPlan, ScrubReport)> {
    let redact = |text: &str| detector.redact(text);
    let (observation_ids, session_ids) = split_rows(rows);
    let mut plan = ScrubPlan::default();
    let mut report = ScrubReport::default();

    let observations = db.list_observations_by_ids_for_scrub(&observation_ids)?;
    report.missing = missing_rows(db, &observation_ids, &session_ids, &observations)?;
    let words_of = |obs: &Observation| detected_secret_words(detector, obs);
    plan_observations(&redact, &words_of, observations, &mut plan, &mut report);
    plan.sessions = redact_rows(
        &redact,
        db.list_session_summaries_by_ids(&session_ids)?,
        SOURCE_SESSION,
        &mut report,
    );
    plan.session_directories = redact_rows(
        &redact,
        db.list_session_directories_by_ids(&session_ids)?,
        SOURCE_SESSION_DIRECTORY,
        &mut report,
    );
    plan.mutations = redact_payloads(
        &redact,
        db.list_mutation_payloads_for_observations(&observation_ids)?,
        &mut report,
    );
    finish_counts(&plan, &mut report);
    Ok((plan, report))
}

fn take_text(redaction: Redaction, findings: &mut Vec<RedactionFinding>) -> String {
    findings.extend(redaction.findings);
    redaction.text
}

fn record(
    report: &mut ScrubReport,
    source: &'static str,
    id: i64,
    findings: Vec<RedactionFinding>,
) {
    report.redactions += findings.len();
    report
        .findings
        .extend(findings.into_iter().map(|f| ScrubFinding {
            source,
            id,
            kind: f.kind,
            context: f.context,
            masked_original: f.masked_original,
        }));
}

fn redact_optional_list(
    redact: RedactFn<'_>,
    items: Option<&[String]>,
    findings: &mut Vec<RedactionFinding>,
) -> Option<Vec<String>> {
    items.map(|items| {
        items
            .iter()
            .map(|item| take_text(redact(item), findings))
            .collect()
    })
}

fn redact_rows(
    redact: RedactFn<'_>,
    rows: Vec<TextRow>,
    source: &'static str,
    report: &mut ScrubReport,
) -> Vec<TextRow> {
    rows.into_iter()
        .filter_map(|row| {
            let r = redact(&row.text);
            if r.findings.is_empty() {
                return None;
            }
            record(report, source, row.id, r.findings);
            Some(TextRow {
                id: row.id,
                text: r.text,
            })
        })
        .collect()
}

fn refresh_content_hash(payload: &mut serde_json::Value) {
    let Some(map) = payload.as_object_mut() else {
        return;
    };
    if !map.contains_key(CONTENT_HASH_FIELD) {
        return;
    }
    let Some(content) = map.get(CONTENT_FIELD).and_then(serde_json::Value::as_str) else {
        return;
    };
    let hash = compute_content_hash(content);
    map.insert(
        CONTENT_HASH_FIELD.to_string(),
        serde_json::Value::String(hash),
    );
}

fn redact_payloads(
    redact: RedactFn<'_>,
    rows: Vec<TextRow>,
    report: &mut ScrubReport,
) -> Vec<TextRow> {
    rows.into_iter()
        .filter_map(|row| {
            let (text, findings) = match serde_json::from_str::<serde_json::Value>(&row.text) {
                Ok(value) => {
                    let mut findings = Vec::new();
                    let mut redacted = redact_json_with(&value, redact, &mut findings);
                    refresh_content_hash(&mut redacted);
                    (serde_json::to_string(&redacted).ok()?, findings)
                }
                Err(_) => {
                    let r = redact(&row.text);
                    (r.text, r.findings)
                }
            };
            if findings.is_empty() {
                return None;
            }
            record(report, SOURCE_MUTATION, row.id, findings);
            Some(TextRow { id: row.id, text })
        })
        .collect()
}

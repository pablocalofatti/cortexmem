use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::db::{Database, Observation};
use crate::memory::detect::Detector;
use crate::memory::gate::{Allowance, GateAction, GateReport, scan_mutations};
use crate::memory::redact::Redactor;
use crate::memory::transfer::import_synced;

const PUSH_BATCH_LIMIT: i64 = 100;
const SYNC_STATE_KEY: &str = "cloud";

#[derive(Debug, Clone)]
pub struct SyncConfig {
    pub server_url: String,
    pub api_key: String,
}

#[derive(Debug, Serialize)]
struct PushPayload {
    mutations: Vec<MutationPayload>,
}

#[derive(Debug, Serialize)]
struct MutationPayload {
    entity: String,
    entity_key: String,
    op: String,
    payload: serde_json::Value,
    project: String,
    occurred_at: String,
}

#[derive(Debug, Deserialize)]
struct PushResponse {
    accepted: i64,
    last_seq: i64,
}

#[derive(Debug, Deserialize)]
struct PullResponse {
    mutations: Vec<PullMutation>,
}

#[derive(Debug, Deserialize)]
struct PullMutation {
    seq: i64,
    entity: String,
    entity_key: String,
    op: String,
    payload: serde_json::Value,
    #[allow(dead_code)]
    project: String,
    #[allow(dead_code)]
    occurred_at: String,
}

#[derive(Debug, Error)]
pub enum CloudSyncError {
    #[error("{}", .report.refusal(GateAction::CloudPush))]
    SecretsFound { seqs: Vec<i64>, report: GateReport },
}

/// Secret handling for a cloud sync: `redactor` applies tier 1 to pulled rows; `detector`
/// gates unpushed mutations, letting `allowance` rows through.
pub struct CloudSecrets<'a> {
    pub redactor: &'a Redactor,
    pub detector: &'a Detector,
    pub allowance: &'a dyn Allowance,
}

/// Push unacked local mutations to the cloud server.
/// Returns the number of mutations accepted by the server.
pub async fn push(db: &Database, config: &SyncConfig, secrets: &CloudSecrets<'_>) -> Result<i64> {
    let mutations = db.list_unacked_mutations(PUSH_BATCH_LIMIT)?;
    if mutations.is_empty() {
        return Ok(0);
    }
    let report = scan_mutations(secrets.detector, &mutations, secrets.allowance);
    if !report.is_clean() {
        return Err(CloudSyncError::SecretsFound {
            seqs: report.mutation_seqs(),
            report,
        }
        .into());
    }

    let last_local_seq = mutations.last().map(|m| m.seq).unwrap_or(0);

    let payload = PushPayload {
        mutations: mutations
            .into_iter()
            .map(|m| {
                let payload_value: serde_json::Value =
                    serde_json::from_str(&m.payload).unwrap_or_else(|e| {
                        tracing::warn!(seq = m.seq, error = %e, "failed to parse mutation payload as JSON");
                        serde_json::Value::Object(Default::default())
                    });
                MutationPayload {
                    entity: m.entity,
                    entity_key: m.entity_key,
                    op: m.op,
                    payload: payload_value,
                    project: m.project,
                    occurred_at: m.occurred_at,
                }
            })
            .collect(),
    };

    let client = reqwest::Client::new();
    let url = format!("{}/sync/push", config.server_url.trim_end_matches('/'));

    let response = client
        .post(&url)
        .bearer_auth(&config.api_key)
        .json(&payload)
        .send()
        .await
        .context("failed to connect to sync server")?;

    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        anyhow::bail!("push failed with status {status}: {body}");
    }

    let push_resp: PushResponse = response
        .json()
        .await
        .context("failed to parse push response")?;

    db.ack_mutations(last_local_seq)?;

    let state = db.get_sync_state(SYNC_STATE_KEY)?;
    let last_pulled = state.as_ref().map(|s| s.last_pulled_seq).unwrap_or(0);
    db.update_sync_state(SYNC_STATE_KEY, push_resp.last_seq, last_pulled, None)?;

    Ok(push_resp.accepted)
}

/// Pull remote mutations from the cloud server and apply them locally.
/// Returns the number of mutations applied.
pub async fn pull(db: &Database, config: &SyncConfig, redactor: &Redactor) -> Result<i64> {
    let state = db.get_sync_state(SYNC_STATE_KEY)?;
    let since_seq = state.as_ref().map(|s| s.last_pulled_seq).unwrap_or(0);

    let client = reqwest::Client::new();
    let url = format!(
        "{}/sync/pull?since_seq={since_seq}",
        config.server_url.trim_end_matches('/')
    );

    let response = client
        .get(&url)
        .bearer_auth(&config.api_key)
        .send()
        .await
        .context("failed to connect to sync server")?;

    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        anyhow::bail!("pull failed with status {status}: {body}");
    }

    let pull_resp: PullResponse = response
        .json()
        .await
        .context("failed to parse pull response")?;

    let count = pull_resp.mutations.len() as i64;
    let mut max_seq = since_seq;

    for m in &pull_resp.mutations {
        if m.seq > max_seq {
            max_seq = m.seq;
        }
        if let Err(e) = apply_remote_mutation(db, m, redactor) {
            tracing::warn!(
                seq = m.seq,
                entity = %m.entity,
                op = %m.op,
                "failed to apply remote mutation: {e}"
            );
        }
    }

    let last_pushed = state.as_ref().map(|s| s.last_pushed_seq).unwrap_or(0);
    db.update_sync_state(SYNC_STATE_KEY, last_pushed, max_seq, None)?;

    Ok(count)
}

/// Apply a single remote mutation to the local database.
fn apply_remote_mutation(db: &Database, m: &PullMutation, redactor: &Redactor) -> Result<()> {
    match (m.entity.as_str(), m.op.as_str()) {
        ("observation", "insert" | "upsert" | "update") => {
            let obs: Observation = serde_json::from_value(m.payload.clone())
                .context("failed to deserialize observation from mutation payload")?;
            import_synced(db, redactor, &[], std::slice::from_ref(&obs))?;
        }
        ("observation", "soft_delete") => {
            let id: i64 = m
                .entity_key
                .parse()
                .context("invalid entity_key for soft_delete")?;
            db.soft_delete(id)?;
        }
        ("observation", "hard_delete") => {
            let id: i64 = m
                .entity_key
                .parse()
                .context("invalid entity_key for hard_delete")?;
            db.hard_delete(id)?;
        }
        _ => {
            tracing::warn!(
                entity = %m.entity,
                op = %m.op,
                "unknown mutation type, skipping"
            );
        }
    }
    Ok(())
}

/// Run a single push-then-pull sync cycle.
/// Returns (pushed_count, pulled_count).
pub async fn sync_once(
    db: &Database,
    config: &SyncConfig,
    secrets: &CloudSecrets<'_>,
) -> Result<(i64, i64)> {
    let pushed = push(db, config, secrets).await?;
    let pulled = pull(db, config, secrets.redactor).await?;
    Ok((pushed, pulled))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::{Arc, Mutex};

    use axum::extract::{Query, State};
    use axum::routing::{get, post};
    use axum::{Json, Router};

    use crate::db::NewObservation;
    use crate::memory::MemoryManager;
    use crate::memory::gate::{NoAllowance, RowRef};

    type CloudLog = Arc<Mutex<Vec<serde_json::Value>>>;

    #[derive(Deserialize)]
    struct SinceSeq {
        since_seq: i64,
    }

    async fn stub_push(
        State(log): State<CloudLog>,
        Json(body): Json<serde_json::Value>,
    ) -> Json<serde_json::Value> {
        let mut log = log.lock().unwrap();
        let incoming = body["mutations"].as_array().cloned().unwrap_or_default();
        for mut m in incoming.clone() {
            m["seq"] = serde_json::json!(log.len() as i64 + 1);
            log.push(m);
        }
        Json(serde_json::json!({"accepted": incoming.len(), "last_seq": log.len()}))
    }

    async fn stub_pull(
        State(log): State<CloudLog>,
        Query(q): Query<SinceSeq>,
    ) -> Json<serde_json::Value> {
        let log = log.lock().unwrap();
        let newer: Vec<_> = log
            .iter()
            .filter(|m| m["seq"].as_i64().unwrap() > q.since_seq)
            .cloned()
            .collect();
        Json(serde_json::json!({ "mutations": newer }))
    }

    async fn stub_cloud() -> (SyncConfig, CloudLog) {
        let log: CloudLog = Arc::default();
        let app = Router::new()
            .route("/sync/push", post(stub_push))
            .route("/sync/pull", get(stub_pull))
            .with_state(log.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let config = SyncConfig {
            server_url: format!("http://{addr}"),
            api_key: "fake-api-key".into(),
        };
        (config, log)
    }

    /// A row device A pushed earlier: its insert sits in the cloud log and is acked on A.
    fn pushed_row(
        mgr: &MemoryManager,
        log: &CloudLog,
        topic_key: Option<&str>,
        content: &str,
    ) -> i64 {
        let id = mgr
            .db()
            .insert_observation(&NewObservation {
                project: "proj".into(),
                title: "pg".into(),
                content: content.into(),
                obs_type: "config".into(),
                concepts: None,
                facts: None,
                files: None,
                topic_key: topic_key.map(String::from),
                scope: "project".into(),
                session_id: None,
            })
            .unwrap();
        let row = mgr.db().get_observation(id).unwrap().unwrap();
        let payload = serde_json::to_value(&row).unwrap();
        let seq = mgr
            .db()
            .insert_sync_mutation(
                "observation",
                &id.to_string(),
                "insert",
                &payload.to_string(),
                "proj",
            )
            .unwrap();
        mgr.db().ack_mutations(seq).unwrap();
        let mut log = log.lock().unwrap();
        let next = log.len() as i64 + 1;
        log.push(serde_json::json!({
            "seq": next, "entity": "observation", "entity_key": id.to_string(),
            "op": "insert", "payload": payload, "project": "proj",
            "occurred_at": "2026-12-01 10:00:00"
        }));
        id
    }

    fn secrets() -> CloudSecrets<'static> {
        static REDACTOR: std::sync::LazyLock<Redactor> =
            std::sync::LazyLock::new(Redactor::default);
        static DETECTOR: std::sync::LazyLock<Detector> =
            std::sync::LazyLock::new(Detector::default);
        CloudSecrets {
            redactor: &REDACTOR,
            detector: &DETECTOR,
            allowance: &NoAllowance,
        }
    }

    fn rows_text(db: &Database, live_only: bool) -> Vec<String> {
        db.list_all_observations_for_export(Some("proj"), !live_only)
            .unwrap()
            .into_iter()
            .map(|o| format!("{:?} {}", o.topic_key, o.content))
            .collect()
    }

    #[tokio::test]
    async fn should_apply_a_pulled_update_mutation_in_place() {
        let db = Database::open_in_memory().unwrap();
        let (config, log) = stub_cloud().await;
        let mgr = MemoryManager::new(Database::open_in_memory().unwrap(), None);
        let id = pushed_row(&mgr, &log, None, "draft notes");
        pull(&db, &config, &Redactor::default()).await.unwrap();
        let mut edited = mgr.db().get_observation(id).unwrap().unwrap();
        edited.content = "final notes".into();
        edited.content_hash = crate::db::compute_content_hash("final notes");
        edited.revision_count += 1;
        log.lock().unwrap().push(serde_json::json!({
            "seq": 2, "entity": "observation", "entity_key": id.to_string(),
            "op": "update", "payload": edited, "project": "proj",
            "occurred_at": "2026-12-01 10:00:00"
        }));

        pull(&db, &config, &Redactor::default()).await.unwrap();

        assert_eq!(rows_text(&db, true), vec!["None final notes".to_string()]);
    }

    #[tokio::test]
    async fn should_send_the_scrubbed_revision_to_cloud_peers() {
        let db_b = Database::open_in_memory().unwrap();
        let (config, log) = stub_cloud().await;
        let mgr = MemoryManager::new(Database::open_in_memory().unwrap(), None);
        let id = pushed_row(&mgr, &log, None, "DB_PASSWORD=Xk29fakeVal9");
        pull(&db_b, &config, &Redactor::default()).await.unwrap();
        assert_eq!(
            rows_text(&db_b, true),
            vec!["None DB_PASSWORD=Xk29fakeVal9".to_string()]
        );

        mgr.scrub_rows(false, &[RowRef::Observation(id)]).unwrap();
        push(mgr.db(), &config, &secrets()).await.unwrap();
        pull(&db_b, &config, &Redactor::default()).await.unwrap();

        assert_eq!(
            rows_text(&db_b, true),
            vec!["None DB_PASSWORD=[REDACTED:secret_assignment]".to_string()]
        );
    }

    #[tokio::test]
    async fn should_retire_the_cloud_peer_row_when_a_scrub_collapses_two_topic_keys() {
        let db_b = Database::open_in_memory().unwrap();
        let (config, log) = stub_cloud().await;
        let mgr = MemoryManager::new(Database::open_in_memory().unwrap(), None);
        let first = pushed_row(&mgr, &log, Some("deploy/pg password=Xk29fakeVal"), "first");
        let second = pushed_row(&mgr, &log, Some("deploy/pg password=Yq38fakeVal"), "second");
        pull(&db_b, &config, &Redactor::default()).await.unwrap();
        assert_eq!(rows_text(&db_b, true).len(), 2);

        let rows = [RowRef::Observation(first), RowRef::Observation(second)];
        mgr.scrub_rows(false, &rows).unwrap();
        push(mgr.db(), &config, &secrets()).await.unwrap();
        pull(&db_b, &config, &Redactor::default()).await.unwrap();

        assert_eq!(
            rows_text(&db_b, true),
            vec!["Some(\"deploy/pg password=[REDACTED:secret_assignment]\") second".to_string()]
        );
        let every_row = rows_text(&db_b, false).join("\n");
        assert!(!every_row.contains("Xk29fakeVal"), "{every_row}");
        assert!(!every_row.contains("Yq38fakeVal"), "{every_row}");
    }

    #[tokio::test]
    async fn should_refuse_push_when_unacked_mutation_holds_secret() {
        let db = Database::open_in_memory().unwrap();
        let payload = serde_json::json!({"content": "password=hunter2"}).to_string();
        let seq = db
            .insert_sync_mutation("observation", "1", "insert", &payload, "proj")
            .unwrap();
        let config = SyncConfig {
            server_url: "http://127.0.0.1:9".into(),
            api_key: "fake-api-key".into(),
        };

        let secrets = CloudSecrets {
            redactor: &Redactor::disabled(),
            detector: &Detector::default(),
            allowance: &crate::memory::gate::NoAllowance,
        };

        let err = push(&db, &config, &secrets).await.unwrap_err();

        let Some(CloudSyncError::SecretsFound { seqs, .. }) = err.downcast_ref::<CloudSyncError>()
        else {
            panic!("unexpected error: {err}");
        };
        assert_eq!(seqs, &vec![seq]);
        assert_eq!(db.list_unacked_mutations(10).unwrap().len(), 1);
    }
}

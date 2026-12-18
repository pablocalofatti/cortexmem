use crate::db::Observation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TierAction {
    Promote(&'static str),
    Archive,
    Unchanged,
}

/// Evaluate what action to take for an observation based on decay rules.
///
/// Rules:
/// - Buffer: access_count >= 2 → promote to Working
/// - Buffer: no access for 30 days → archive
/// - Working: access_count >= 5 OR revision_count >= 3 → promote to Core
/// - Working: no access for 90 days → archive
/// - Core: never archive, never demote
pub fn evaluate_tier(obs: &Observation) -> TierAction {
    let days_since_update = days_since(obs.last_activity_at());

    match obs.tier.as_str() {
        "buffer" => {
            if obs.access_count >= 2 {
                TierAction::Promote("working")
            } else if days_since_update >= 30 {
                TierAction::Archive
            } else {
                TierAction::Unchanged
            }
        }
        "working" => {
            if obs.access_count >= 5 || obs.revision_count >= 3 {
                TierAction::Promote("core")
            } else if days_since_update >= 90 {
                TierAction::Archive
            } else {
                TierAction::Unchanged
            }
        }
        "core" => TierAction::Unchanged,
        _ => TierAction::Unchanged,
    }
}

fn days_since(datetime_str: &str) -> i64 {
    let Ok(dt) = chrono::NaiveDateTime::parse_from_str(datetime_str, "%Y-%m-%d %H:%M:%S") else {
        return 0;
    };

    let now = chrono::Utc::now().naive_utc();
    (now - dt).num_days().max(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer_row(updated_at: &str, last_accessed_at: Option<&str>) -> Observation {
        Observation {
            id: 1,
            session_id: None,
            project: "proj".into(),
            topic_key: None,
            obs_type: "discovery".into(),
            title: "t".into(),
            content: "c".into(),
            concepts: None,
            facts: None,
            files: None,
            scope: "project".into(),
            tier: "buffer".into(),
            access_count: 1,
            revision_count: 1,
            content_hash: String::new(),
            created_at: updated_at.into(),
            updated_at: updated_at.into(),
            deleted_at: None,
            origin_id: None,
            last_accessed_at: last_accessed_at.map(String::from),
        }
    }

    #[test]
    fn should_keep_a_stale_buffer_row_that_was_read_recently() {
        let now = chrono::Utc::now()
            .naive_utc()
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();

        let read = evaluate_tier(&buffer_row("2020-01-01 00:00:00", Some(&now)));
        let unread = evaluate_tier(&buffer_row("2020-01-01 00:00:00", None));

        assert_eq!(read, TierAction::Unchanged);
        assert_eq!(unread, TierAction::Archive);
    }
}

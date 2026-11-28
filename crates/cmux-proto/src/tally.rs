//! Per-workspace unread notification counts.
//!
//! Ported from `SharedKit/WorkspaceNotificationTally.swift`.

use std::collections::{HashMap, HashSet};

use crate::models::NotificationRecord;

/// Counts records whose id is not in `read_ids`, grouped by workspace. Workspaces with no
/// unread records are absent from the result.
pub fn unread_counts(
    records: &[NotificationRecord],
    read_ids: &HashSet<String>,
) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for record in records.iter().filter(|r| !read_ids.contains(&r.id)) {
        *counts.entry(record.workspace_id.clone()).or_insert(0) += 1;
    }
    counts
}

/// The ids of every record in `workspace_id`, for marking them read.
pub fn ids_in_workspace(records: &[NotificationRecord], workspace_id: &str) -> HashSet<String> {
    records
        .iter()
        .filter(|r| r.workspace_id == workspace_id)
        .map(|r| r.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, workspace: &str) -> NotificationRecord {
        NotificationRecord {
            id: id.into(),
            workspace_id: workspace.into(),
            surface_id: None,
            title: "t".into(),
            subtitle: None,
            body: "b".into(),
            ts: 0,
            thread_id: format!("workspace-{workspace}"),
        }
    }

    #[test]
    fn counts_unread_per_workspace() {
        let records = [record("1", "a"), record("2", "a"), record("3", "b")];
        let counts = unread_counts(&records, &HashSet::new());
        assert_eq!(counts["a"], 2);
        assert_eq!(counts["b"], 1);
    }

    #[test]
    fn read_ids_are_excluded_and_zero_counts_omitted() {
        let records = [record("1", "a"), record("2", "b")];
        let read = HashSet::from(["2".to_owned()]);
        let counts = unread_counts(&records, &read);
        assert_eq!(counts.get("a"), Some(&1));
        assert!(!counts.contains_key("b"));
    }

    #[test]
    fn empty_records_give_empty_counts() {
        assert!(unread_counts(&[], &HashSet::new()).is_empty());
    }

    #[test]
    fn ids_for_one_workspace() {
        let records = [record("1", "a"), record("2", "b"), record("3", "a")];
        assert_eq!(
            ids_in_workspace(&records, "a"),
            HashSet::from(["1".to_owned(), "3".to_owned()])
        );
        assert!(ids_in_workspace(&records, "zzz").is_empty());
    }

    #[test]
    fn swift_tally_cases_with_swift_ids() {
        // Ports `WorkspaceNotificationTallyTests` with its own ids and workspace names, so a
        // rule that special-cases one workspace cannot pass by accident.
        let records = [record("1", "A"), record("2", "A"), record("3", "B")];
        let read = |ids: &[&str]| {
            ids.iter()
                .map(|id| (*id).to_owned())
                .collect::<HashSet<_>>()
        };

        let counts = unread_counts(&records, &HashSet::new());
        assert_eq!(counts, HashMap::from([("A".into(), 2), ("B".into(), 1)]));

        let counts = unread_counts(&records, &read(&["1"]));
        assert_eq!(counts, HashMap::from([("A".into(), 1), ("B".into(), 1)]));

        let counts = unread_counts(&records, &read(&["1", "2"]));
        assert_eq!(counts.get("A"), None);
        assert_eq!(counts.get("B"), Some(&1));

        assert_eq!(ids_in_workspace(&records, "A"), read(&["1", "2"]));
        assert_eq!(ids_in_workspace(&records, "B"), read(&["3"]));
    }

    #[test]
    fn workspace_names_are_matched_exactly() {
        let records = [record("1", "w"), record("2", "W"), record("3", "w ")];
        assert_eq!(
            ids_in_workspace(&records, "w"),
            HashSet::from(["1".to_owned()])
        );
        assert_eq!(unread_counts(&records, &HashSet::new()).len(), 3);
    }
}

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetricsTotals {
    pub peeks: u64,
    pub finds: u64,
    pub edits: u64,
    #[serde(default)]
    pub commits: u64,
    #[serde(default)]
    pub lines_added: u64,
    #[serde(default)]
    pub lines_removed: u64,
    #[serde(default)]
    pub files_modified: BTreeSet<String>,
    pub peek_bytes_returned: u64,
    pub peek_full_file_bytes: u64,
    /// Gross input credit: bytes a whole-file read would have cost beyond
    /// what the first peek of each file returned.
    pub input_bytes_saved: u64,
    /// Response bytes the caller read that a whole-file read would not have
    /// cost: repeat peeks, `find` output, and edit responses.
    #[serde(default)]
    pub input_bytes_spent: u64,
    #[serde(default)]
    pub rejected_edits: u64,
    pub output_bytes_saved: u64,
}

impl MetricsTotals {
    pub fn net_input_bytes_saved(&self) -> u64 {
        self.input_bytes_saved
            .saturating_sub(self.input_bytes_spent)
    }

    pub fn est_input_tokens_saved(&self) -> u64 {
        self.net_input_bytes_saved() / 4
    }

    pub fn est_output_tokens_saved(&self) -> u64 {
        self.output_bytes_saved / 4
    }

    pub fn est_total_tokens_saved(&self) -> u64 {
        self.net_input_bytes_saved()
            .saturating_add(self.output_bytes_saved)
            / 4
    }

    pub fn add_assign(&mut self, other: &Self) {
        self.peeks = self.peeks.saturating_add(other.peeks);
        self.finds = self.finds.saturating_add(other.finds);
        self.edits = self.edits.saturating_add(other.edits);
        self.commits = self.commits.saturating_add(other.commits);
        self.lines_added = self.lines_added.saturating_add(other.lines_added);
        self.lines_removed = self.lines_removed.saturating_add(other.lines_removed);
        for path in &other.files_modified {
            self.files_modified.insert(path.clone());
        }
        self.peek_bytes_returned = self
            .peek_bytes_returned
            .saturating_add(other.peek_bytes_returned);
        self.peek_full_file_bytes = self
            .peek_full_file_bytes
            .saturating_add(other.peek_full_file_bytes);
        self.input_bytes_saved = self
            .input_bytes_saved
            .saturating_add(other.input_bytes_saved);
        self.input_bytes_spent = self
            .input_bytes_spent
            .saturating_add(other.input_bytes_spent);
        self.rejected_edits = self.rejected_edits.saturating_add(other.rejected_edits);
        self.output_bytes_saved = self
            .output_bytes_saved
            .saturating_add(other.output_bytes_saved);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatsSummary {
    pub totals: MetricsTotals,
    pub by_actor: BTreeMap<String, MetricsTotals>,
    pub est_input_tokens_saved: u64,
    pub est_output_tokens_saved: u64,
    pub est_total_tokens_saved: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MetricsTracker {
    by_actor: BTreeMap<String, MetricsTotals>,
    /// Paths each actor has peeked. A native tool reads a file once, so
    /// only the first peek of a path earns the whole-file credit.
    peeked_paths: BTreeMap<String, BTreeSet<String>>,
}

impl MetricsTracker {
    pub fn from_parts(
        by_actor: BTreeMap<String, MetricsTotals>,
        peeked_paths: BTreeMap<String, BTreeSet<String>>,
    ) -> Self {
        Self {
            by_actor,
            peeked_paths,
        }
    }

    pub fn by_actor(&self) -> &BTreeMap<String, MetricsTotals> {
        &self.by_actor
    }

    pub fn peeked_paths(&self) -> &BTreeMap<String, BTreeSet<String>> {
        &self.peeked_paths
    }
    pub fn record_find(&mut self, actor: &str, response_bytes: usize) {
        let entry = self.by_actor.entry(actor.to_string()).or_default();
        entry.finds = entry.finds.saturating_add(1);
        entry.input_bytes_spent = entry
            .input_bytes_spent
            .saturating_add(response_bytes as u64);
    }

    pub fn record_peek(
        &mut self,
        actor: &str,
        path: &str,
        full_file_bytes: usize,
        returned_bytes: usize,
    ) {
        let first_peek = self
            .peeked_paths
            .entry(actor.to_string())
            .or_default()
            .insert(path.to_string());
        let entry = self.by_actor.entry(actor.to_string()).or_default();
        entry.peeks = entry.peeks.saturating_add(1);
        entry.peek_full_file_bytes = entry
            .peek_full_file_bytes
            .saturating_add(full_file_bytes as u64);
        entry.peek_bytes_returned = entry
            .peek_bytes_returned
            .saturating_add(returned_bytes as u64);
        if first_peek {
            let saved = full_file_bytes.saturating_sub(returned_bytes) as u64;
            entry.input_bytes_saved = entry.input_bytes_saved.saturating_add(saved);
        } else {
            entry.input_bytes_spent = entry
                .input_bytes_spent
                .saturating_add(returned_bytes as u64);
        }
    }

    pub fn record_edit(&mut self, actor: &str, output_bytes_saved: usize, response_bytes: usize) {
        let entry = self.by_actor.entry(actor.to_string()).or_default();
        entry.edits = entry.edits.saturating_add(1);
        entry.output_bytes_saved = entry
            .output_bytes_saved
            .saturating_add(output_bytes_saved as u64);
        entry.input_bytes_spent = entry
            .input_bytes_spent
            .saturating_add(response_bytes as u64);
    }

    pub fn record_rejected_edit(&mut self, actor: &str, response_bytes: usize) {
        let entry = self.by_actor.entry(actor.to_string()).or_default();
        entry.rejected_edits = entry.rejected_edits.saturating_add(1);
        entry.input_bytes_spent = entry
            .input_bytes_spent
            .saturating_add(response_bytes as u64);
    }

    pub fn record_commit(
        &mut self,
        actor: &str,
        files: &[String],
        lines_added: u64,
        lines_removed: u64,
    ) {
        let entry = self.by_actor.entry(actor.to_string()).or_default();
        entry.commits = entry.commits.saturating_add(1);
        entry.lines_added = entry.lines_added.saturating_add(lines_added);
        entry.lines_removed = entry.lines_removed.saturating_add(lines_removed);
        for file in files {
            entry.files_modified.insert(file.clone());
        }
    }

    pub fn reset(&mut self) {
        self.by_actor.clear();
        self.peeked_paths.clear();
    }

    pub fn summary(&self, by: Option<&str>) -> StatsSummary {
        let mut by_actor = BTreeMap::new();
        let mut totals = MetricsTotals::default();

        if let Some(actor) = by {
            if let Some(metrics) = self.by_actor.get(actor) {
                totals = metrics.clone();
                by_actor.insert(actor.to_string(), metrics.clone());
            }
        } else {
            for (actor, metrics) in &self.by_actor {
                totals.add_assign(metrics);
                by_actor.insert(actor.clone(), metrics.clone());
            }
        }

        let est_input_tokens_saved = totals.est_input_tokens_saved();
        let est_output_tokens_saved = totals.est_output_tokens_saved();
        let est_total_tokens_saved = totals.est_total_tokens_saved();

        StatsSummary {
            totals,
            by_actor,
            est_input_tokens_saved,
            est_output_tokens_saved,
            est_total_tokens_saved,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_peek_find_and_edit_with_saturating_math() {
        let mut tracker = MetricsTracker::default();
        tracker.record_find("agent-a", 0);
        tracker.record_peek("agent-a", "big.rs", 1000, 200);
        // Returned bytes larger than full file (e.g. viewport header) must saturate to 0 saved.
        tracker.record_peek("agent-a", "small.rs", 50, 90);
        tracker.record_edit("agent-a", 400, 0);

        let summary = tracker.summary(None);
        assert_eq!(summary.totals.finds, 1);
        assert_eq!(summary.totals.peeks, 2);
        assert_eq!(summary.totals.edits, 1);
        assert_eq!(summary.totals.peek_full_file_bytes, 1050);
        assert_eq!(summary.totals.peek_bytes_returned, 290);
        assert_eq!(summary.totals.input_bytes_saved, 800);
        assert_eq!(summary.totals.output_bytes_saved, 400);
        assert_eq!(summary.est_input_tokens_saved, 200);
        assert_eq!(summary.est_output_tokens_saved, 100);
        assert_eq!(summary.est_total_tokens_saved, 300);
    }

    #[test]
    fn aggregates_multiple_actors_and_filters_by_actor() {
        let mut tracker = MetricsTracker::default();
        tracker.record_peek("agent-a", "file.rs", 400, 100);
        tracker.record_edit("agent-a", 120, 0);
        tracker.record_find("agent-b", 0);
        tracker.record_peek("agent-b", "file.rs", 800, 200);
        tracker.record_edit("agent-b", 280, 0);

        let all = tracker.summary(None);
        assert_eq!(all.by_actor.len(), 2);
        assert_eq!(all.totals.peeks, 2);
        assert_eq!(all.totals.finds, 1);
        assert_eq!(all.totals.edits, 2);
        assert_eq!(all.totals.input_bytes_saved, 900);
        assert_eq!(all.totals.output_bytes_saved, 400);
        assert_eq!(all.est_total_tokens_saved, 325);

        let only_a = tracker.summary(Some("agent-a"));
        assert_eq!(only_a.by_actor.len(), 1);
        assert!(only_a.by_actor.contains_key("agent-a"));
        assert_eq!(only_a.totals.input_bytes_saved, 300);
        assert_eq!(only_a.totals.output_bytes_saved, 120);
        assert_eq!(only_a.est_total_tokens_saved, 105);

        let missing = tracker.summary(Some("agent-z"));
        assert!(missing.by_actor.is_empty());
        assert_eq!(missing.totals, MetricsTotals::default());
        assert_eq!(missing.est_total_tokens_saved, 0);
    }

    #[test]
    fn records_commit_files_and_line_counts() {
        let mut tracker = MetricsTracker::default();
        tracker.record_commit("agent-a", &["src/a.rs".into(), "src/b.rs".into()], 10, 3);
        tracker.record_commit("agent-a", &["src/a.rs".into()], 2, 1);
        tracker.record_commit("agent-b", &["src/c.rs".into()], 4, 0);

        let all = tracker.summary(None);
        assert_eq!(all.totals.commits, 3);
        assert_eq!(all.totals.lines_added, 16);
        assert_eq!(all.totals.lines_removed, 4);
        assert_eq!(all.totals.files_modified.len(), 3);
        assert!(all.totals.files_modified.contains("src/a.rs"));
        assert!(all.totals.files_modified.contains("src/b.rs"));
        assert!(all.totals.files_modified.contains("src/c.rs"));

        let only_a = tracker.summary(Some("agent-a"));
        assert_eq!(only_a.totals.commits, 2);
        assert_eq!(only_a.totals.lines_added, 12);
        assert_eq!(only_a.totals.lines_removed, 4);
        assert_eq!(only_a.totals.files_modified.len(), 2);
    }

    #[test]
    fn reset_clears_all_recorded_metrics() {
        let mut tracker = MetricsTracker::default();
        tracker.record_find("agent-a", 0);
        tracker.record_peek("agent-a", "file.rs", 500, 100);
        tracker.record_edit("agent-a", 200, 0);

        tracker.reset();

        let summary = tracker.summary(None);
        assert!(summary.by_actor.is_empty());
        assert_eq!(summary.totals, MetricsTotals::default());
        assert_eq!(summary.est_total_tokens_saved, 0);
    }

    #[test]
    fn repeat_peek_by_same_actor_credits_nothing_and_counts_as_spent() {
        let mut tracker = MetricsTracker::default();
        tracker.record_peek("agent-a", "big.rs", 1000, 200);
        let first = tracker.summary(None);
        assert_eq!(first.totals.input_bytes_saved, 800);
        assert_eq!(first.totals.input_bytes_spent, 0);

        tracker.record_peek("agent-a", "big.rs", 1000, 150);
        let second = tracker.summary(None);
        assert_eq!(second.totals.peeks, 2);
        assert_eq!(second.totals.input_bytes_saved, 800);
        assert_eq!(second.totals.input_bytes_spent, 150);
        assert_eq!(second.est_input_tokens_saved, 162);
    }

    #[test]
    fn same_path_peeked_by_another_actor_credits_again() {
        let mut tracker = MetricsTracker::default();
        tracker.record_peek("agent-a", "big.rs", 1000, 200);
        tracker.record_peek("agent-b", "big.rs", 1000, 300);
        tracker.record_peek("agent-a", "other.rs", 500, 100);

        let summary = tracker.summary(None);
        assert_eq!(summary.totals.input_bytes_saved, 800 + 700 + 400);
        assert_eq!(summary.totals.input_bytes_spent, 0);
        assert_eq!(summary.by_actor["agent-b"].input_bytes_saved, 700);
    }

    #[test]
    fn find_edit_and_rejected_edit_bytes_accumulate_as_spent() {
        let mut tracker = MetricsTracker::default();
        tracker.record_find("agent-a", 40);
        tracker.record_find("agent-a", 10);
        tracker.record_edit("agent-a", 100, 30);
        tracker.record_rejected_edit("agent-a", 25);
        tracker.record_rejected_edit("agent-a", 5);

        let totals = tracker.summary(None).totals;
        assert_eq!(totals.finds, 2);
        assert_eq!(totals.edits, 1);
        assert_eq!(totals.rejected_edits, 2);
        assert_eq!(totals.input_bytes_spent, 110);
        assert_eq!(totals.input_bytes_saved, 0);
        assert_eq!(totals.output_bytes_saved, 100);
    }

    #[test]
    fn net_input_saturates_at_zero_when_spent_exceeds_saved() {
        let mut tracker = MetricsTracker::default();
        tracker.record_peek("agent-a", "small.rs", 100, 60);
        tracker.record_find("agent-a", 500);
        tracker.record_edit("agent-a", 80, 0);

        let summary = tracker.summary(None);
        assert_eq!(summary.totals.input_bytes_saved, 40);
        assert_eq!(summary.totals.input_bytes_spent, 500);
        assert_eq!(summary.est_input_tokens_saved, 0);
        assert_eq!(summary.est_output_tokens_saved, 20);
        assert_eq!(summary.est_total_tokens_saved, 20);
    }

    #[test]
    fn summary_totals_and_actor_filter_include_spent_and_rejected() {
        let mut tracker = MetricsTracker::default();
        tracker.record_peek("agent-a", "big.rs", 1000, 200);
        tracker.record_find("agent-a", 40);
        tracker.record_rejected_edit("agent-a", 20);
        tracker.record_peek("agent-b", "big.rs", 1000, 100);
        tracker.record_peek("agent-b", "big.rs", 1000, 100);
        tracker.record_rejected_edit("agent-b", 8);
        tracker.record_rejected_edit("agent-b", 8);

        let all = tracker.summary(None);
        assert_eq!(all.totals.input_bytes_saved, 1700);
        assert_eq!(all.totals.input_bytes_spent, 60 + 116);
        assert_eq!(all.totals.rejected_edits, 3);
        assert_eq!(all.est_input_tokens_saved, (1700 - 176) / 4);

        let only_b = tracker.summary(Some("agent-b"));
        assert_eq!(only_b.totals.input_bytes_saved, 900);
        assert_eq!(only_b.totals.input_bytes_spent, 116);
        assert_eq!(only_b.totals.rejected_edits, 2);
        assert_eq!(only_b.est_input_tokens_saved, (900 - 116) / 4);
    }

    #[test]
    fn reset_clears_peeked_paths_so_first_peek_credits_again() {
        let mut tracker = MetricsTracker::default();
        tracker.record_peek("agent-a", "big.rs", 1000, 200);
        tracker.reset();
        tracker.record_peek("agent-a", "big.rs", 1000, 200);

        let totals = tracker.summary(None).totals;
        assert_eq!(totals.input_bytes_saved, 800);
        assert_eq!(totals.input_bytes_spent, 0);
    }

    #[test]
    fn totals_without_new_fields_deserialize_with_zero_defaults() {
        let json = r#"{"peeks":1,"finds":0,"edits":0,"peek_bytes_returned":10,
            "peek_full_file_bytes":50,"input_bytes_saved":40,"output_bytes_saved":0}"#;
        let totals: MetricsTotals = serde_json::from_str(json).unwrap();
        assert_eq!(totals.input_bytes_spent, 0);
        assert_eq!(totals.rejected_edits, 0);
        assert_eq!(totals.est_input_tokens_saved(), 10);
    }

    fn next_random(state: &mut u64) -> usize {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (*state >> 33) as usize
    }

    fn record_random_event(tracker: &mut MetricsTracker, state: &mut u64) {
        let actors = ["agent-a", "agent-b", "agent-c"];
        let paths = ["one.rs", "two.rs", "three.rs", "four.rs"];
        let actor = actors[next_random(state) % actors.len()];
        let size = next_random(state) % 5000;
        match next_random(state) % 6 {
            0 | 1 => {
                let path = paths[next_random(state) % paths.len()];
                let returned = next_random(state) % 6000;
                tracker.record_peek(actor, path, size, returned);
            }
            2 => tracker.record_find(actor, size),
            3 => tracker.record_edit(actor, next_random(state) % 3000, size),
            4 => tracker.record_rejected_edit(actor, size),
            _ => {
                if next_random(state).is_multiple_of(20) {
                    tracker.reset();
                }
            }
        }
    }

    #[test]
    fn net_input_never_exceeds_gross_for_generated_event_sequences() {
        let mut state = 0x5eed_u64;
        for _ in 0..300 {
            let mut tracker = MetricsTracker::default();
            for _ in 0..(next_random(&mut state) % 60) {
                record_random_event(&mut tracker, &mut state);
                let summary = tracker.summary(None);
                let totals = &summary.totals;
                assert!(summary.est_input_tokens_saved * 4 <= totals.input_bytes_saved);
                assert_eq!(
                    summary.est_input_tokens_saved,
                    totals
                        .input_bytes_saved
                        .saturating_sub(totals.input_bytes_spent)
                        / 4
                );
                assert!(summary.est_total_tokens_saved >= summary.est_output_tokens_saved);
                for (actor, metrics) in &summary.by_actor {
                    assert!(metrics.est_input_tokens_saved() * 4 <= metrics.input_bytes_saved);
                    assert_eq!(tracker.summary(Some(actor)).totals, *metrics);
                }
            }
        }
    }
}

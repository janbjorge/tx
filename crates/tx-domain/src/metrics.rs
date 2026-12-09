use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetricsTotals {
    pub peeks: u64,
    pub finds: u64,
    pub edits: u64,
    pub peek_bytes_returned: u64,
    pub peek_full_file_bytes: u64,
    pub input_bytes_saved: u64,
    pub output_bytes_saved: u64,
}

impl MetricsTotals {
    pub fn est_input_tokens_saved(&self) -> u64 {
        self.input_bytes_saved / 4
    }

    pub fn est_output_tokens_saved(&self) -> u64 {
        self.output_bytes_saved / 4
    }

    pub fn est_total_tokens_saved(&self) -> u64 {
        self.input_bytes_saved
            .saturating_add(self.output_bytes_saved)
            / 4
    }

    pub fn add_assign(&mut self, other: &Self) {
        self.peeks = self.peeks.saturating_add(other.peeks);
        self.finds = self.finds.saturating_add(other.finds);
        self.edits = self.edits.saturating_add(other.edits);
        self.peek_bytes_returned = self
            .peek_bytes_returned
            .saturating_add(other.peek_bytes_returned);
        self.peek_full_file_bytes = self
            .peek_full_file_bytes
            .saturating_add(other.peek_full_file_bytes);
        self.input_bytes_saved = self
            .input_bytes_saved
            .saturating_add(other.input_bytes_saved);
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

#[derive(Debug, Clone, Default)]
pub struct MetricsTracker {
    by_actor: BTreeMap<String, MetricsTotals>,
}

impl MetricsTracker {
    pub fn record_find(&mut self, actor: &str) {
        let entry = self.by_actor.entry(actor.to_string()).or_default();
        entry.finds = entry.finds.saturating_add(1);
    }

    pub fn record_peek(&mut self, actor: &str, full_file_bytes: usize, returned_bytes: usize) {
        let entry = self.by_actor.entry(actor.to_string()).or_default();
        entry.peeks = entry.peeks.saturating_add(1);
        entry.peek_full_file_bytes = entry
            .peek_full_file_bytes
            .saturating_add(full_file_bytes as u64);
        entry.peek_bytes_returned = entry
            .peek_bytes_returned
            .saturating_add(returned_bytes as u64);
        let saved = full_file_bytes.saturating_sub(returned_bytes) as u64;
        entry.input_bytes_saved = entry.input_bytes_saved.saturating_add(saved);
    }

    pub fn record_edit(&mut self, actor: &str, output_bytes_saved: usize) {
        let entry = self.by_actor.entry(actor.to_string()).or_default();
        entry.edits = entry.edits.saturating_add(1);
        entry.output_bytes_saved = entry
            .output_bytes_saved
            .saturating_add(output_bytes_saved as u64);
    }

    pub fn reset(&mut self) {
        self.by_actor.clear();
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
        tracker.record_find("agent-a");
        tracker.record_peek("agent-a", 1000, 200);
        // Returned bytes larger than full file (e.g. viewport header) must saturate to 0 saved.
        tracker.record_peek("agent-a", 50, 90);
        tracker.record_edit("agent-a", 400);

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
        tracker.record_peek("agent-a", 400, 100);
        tracker.record_edit("agent-a", 120);
        tracker.record_find("agent-b");
        tracker.record_peek("agent-b", 800, 200);
        tracker.record_edit("agent-b", 280);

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
    fn reset_clears_all_recorded_metrics() {
        let mut tracker = MetricsTracker::default();
        tracker.record_find("agent-a");
        tracker.record_peek("agent-a", 500, 100);
        tracker.record_edit("agent-a", 200);

        tracker.reset();

        let summary = tracker.summary(None);
        assert!(summary.by_actor.is_empty());
        assert_eq!(summary.totals, MetricsTotals::default());
        assert_eq!(summary.est_total_tokens_saved, 0);
    }
}

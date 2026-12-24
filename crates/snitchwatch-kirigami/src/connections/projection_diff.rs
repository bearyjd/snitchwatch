//! Row-range diff between two grouped projections.
//!
//! Live flushes, expand/collapse and filter changes swap the projection with
//! ranged model signals instead of a reset, so the view keeps its scroll
//! position, selection and delegates. The projection is a flat list where each
//! entry has a stable identity (the group key or the row id). [`diff`] pairs
//! entries by identity and yields, in the order they must be applied:
//! removals, moves, insertions, then the paired entries whose content (the
//! expand flag, the counts) differs.
//!
//! The common prefix and suffix are skipped without hashing; the rest is
//! linear, plus `O(m log m)` for the longest run of entries that need not move.

use std::collections::HashMap;
use std::ops::Range;

use super::grouping::VisibleEntry;

/// The most row-range signals (removals, moves, insertions) worth emitting.
/// A diff with more is not to be applied: the model resets instead.
pub const MAX_STRUCTURAL_SIGNALS: usize = 256;

/// One `beginMoveRows`: `len` rows at `from` go before the row now at `to`
/// (both in the list as it is just before this move).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Move {
    pub from: usize,
    pub len: usize,
    pub to: usize,
}

impl Move {
    /// Do to `list` what the move does to the model's rows.
    pub fn apply<T>(&self, list: &mut [T]) {
        if self.to > self.from {
            list[self.from..self.to].rotate_left(self.len);
        } else {
            list[self.to..self.from + self.len].rotate_right(self.len);
        }
    }
}

/// How to turn the old projection into the new one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectionDiff {
    /// Old-list ranges to remove, highest first, so each stays valid.
    pub removed: Vec<Range<usize>>,
    /// Moves to apply in order once the removals are done.
    pub moved: Vec<Move>,
    /// New-list ranges to insert, lowest first.
    pub inserted: Vec<Range<usize>>,
    /// New-list indices of kept entries whose content differs.
    pub changed: Vec<usize>,
}

impl ProjectionDiff {
    /// Row-range signals this diff costs.
    pub fn signals(&self) -> usize {
        self.removed.len() + self.moved.len() + self.inserted.len()
    }

    /// Rows the model has to signal about; the O(changed) bound the
    /// performance test pins.
    pub fn touched(&self) -> usize {
        self.removed.iter().map(Range::len).sum::<usize>()
            + self.moved.iter().map(|m| m.len).sum::<usize>()
            + self.inserted.iter().map(Range::len).sum::<usize>()
            + self.changed.len()
    }
}

#[derive(PartialEq, Eq, Hash)]
enum Identity<'a> {
    Process(&'a str),
    Domain(&'a str, &'a str),
    Host(&'a str, &'a str, &'a str),
    Row(&'a str),
}

fn identity(entry: &VisibleEntry) -> Identity<'_> {
    match entry {
        VisibleEntry::ProcessHeader { key, .. } => Identity::Process(key),
        VisibleEntry::DomainHeader {
            process_key, key, ..
        } => Identity::Domain(process_key, key),
        VisibleEntry::HostHeader {
            process_key,
            domain_key,
            key,
            ..
        } => Identity::Host(process_key, domain_key, key),
        VisibleEntry::Row { id, .. } => Identity::Row(id),
    }
}

/// Contiguous runs of the ascending `indices`.
pub fn ranges(indices: impl IntoIterator<Item = usize>) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for i in indices {
        match out.last_mut() {
            Some(run) if run.end == i => run.end += 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

/// Which values of `order` (a permutation of `0..order.len()`) belong to one
/// longest increasing subsequence: the entries that can stay where they are.
fn longest_increasing(order: &[usize]) -> Vec<bool> {
    // `tails[n]`: position of the smallest value ending a run of length n+1.
    let mut tails: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = vec![None; order.len()];
    for (at, &value) in order.iter().enumerate() {
        let len = tails.partition_point(|&t| order[t] < value);
        before[at] = len.checked_sub(1).map(|n| tails[n]);
        match tails.get_mut(len) {
            Some(tail) => *tail = at,
            None => tails.push(at),
        }
    }
    let mut stays = vec![false; order.len()];
    let mut next = tails.last().copied();
    while let Some(at) = next {
        stays[order[at]] = true;
        next = before[at];
    }
    stays
}

/// The moves that reorder `0..order.len()` into `order`. Stops, incomplete,
/// once past `MAX_STRUCTURAL_SIGNALS` rather than go quadratic.
fn moves_into(order: &[usize]) -> Vec<Move> {
    let mut moves = Vec::new();
    if order.windows(2).all(|w| w[0] < w[1]) {
        return moves;
    }
    let stays = longest_increasing(order);
    let mut current: Vec<usize> = (0..order.len()).collect();
    let position = |list: &[usize], v: usize| list.iter().position(|&x| x == v).expect("kept");
    let mut k = 0;
    while k < order.len() && moves.len() <= MAX_STRUCTURAL_SIGNALS {
        if stays[order[k]] {
            k += 1;
            continue;
        }
        let from = position(&current, order[k]);
        let mut len = 1;
        while k + len < order.len()
            && !stays[order[k + len]]
            && current.get(from + len) == Some(&order[k + len])
        {
            len += 1;
        }
        // Right after the entry that precedes the run in the new order.
        let to = match k {
            0 => 0,
            _ => position(&current, order[k - 1]) + 1,
        };
        if to < from || to > from + len {
            let step = Move { from, len, to };
            step.apply(&mut current);
            moves.push(step);
        }
        k += len;
    }
    moves
}

/// Diff `old` against `new` by entry identity.
pub fn diff(old: &[VisibleEntry], new: &[VisibleEntry]) -> ProjectionDiff {
    let max = old.len().min(new.len());
    let prefix = (0..max)
        .take_while(|&i| identity(&old[i]) == identity(&new[i]))
        .count();
    let suffix = (0..max - prefix)
        .take_while(|&j| identity(&old[old.len() - 1 - j]) == identity(&new[new.len() - 1 - j]))
        .count();
    let (old_end, new_end) = (old.len() - suffix, new.len() - suffix);

    let unmatched: HashMap<Identity<'_>, usize> =
        (prefix..old_end).map(|i| (identity(&old[i]), i)).collect();
    let mut unmatched = unmatched;
    // The old index each entry of the new middle had.
    let was: Vec<Option<usize>> = (prefix..new_end)
        .map(|j| unmatched.remove(&identity(&new[j])))
        .collect();

    let mut kept = vec![false; old_end - prefix];
    for &i in was.iter().flatten() {
        kept[i - prefix] = true;
    }
    let mut removed = ranges((prefix..old_end).filter(|&i| !kept[i - prefix]));
    removed.reverse();

    // Where each kept entry stands once the removals are done.
    let mut rank = vec![0; old_end - prefix];
    for (n, i) in (0..old_end - prefix).filter(|&i| kept[i]).enumerate() {
        rank[i] = n;
    }
    let order: Vec<usize> = was.iter().flatten().map(|&i| rank[i - prefix]).collect();
    let mut moved = moves_into(&order);
    for step in &mut moved {
        step.from += prefix;
        step.to += prefix;
    }

    let inserted = ranges(
        was.iter()
            .enumerate()
            .filter(|(_, i)| i.is_none())
            .map(|(j, _)| prefix + j),
    );

    let changed = (0..prefix)
        .filter(|&i| old[i] != new[i])
        .chain(
            was.iter()
                .enumerate()
                .filter_map(|(j, i)| (old[(*i)?] != new[prefix + j]).then_some(prefix + j)),
        )
        .chain((new_end..new.len()).filter(|&j| old[j + old.len() - new.len()] != new[j]))
        .collect();

    ProjectionDiff {
        removed,
        moved,
        inserted,
        changed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connections::filter::ConnectionFilter;
    use crate::connections::grouping::GroupTree;
    use snitchwatch_bridge::ws_messages::ConnectionRow;
    use std::collections::HashMap;

    fn row(id: usize, process: usize, domain: usize, host: usize) -> ConnectionRow {
        ConnectionRow {
            id: format!("r{id}"),
            process: format!("proc{process}"),
            process_path: None,
            dst_host: format!("h{host}.d{domain}.example"),
            dst_ip: "1.1.1.1".to_string(),
            dst_port: 443,
            protocol: "tcp".to_string(),
            src_ip: None,
            src_port: None,
            direction: "outgoing".to_string(),
            action: Some("allow".to_string()),
            bytes_sent: 0,
            bytes_received: 0,
            started_at_ms: 0,
            matched_rule: None,
            auto_answer: None,
            answer_deadline_ms: None,
            deferred: false,
            decided_by_default: false,
        }
    }

    /// 5 programs x 10 domains x 10 hosts x 10 connections = 5000 rows.
    fn rows_5k() -> Vec<ConnectionRow> {
        let mut rows = Vec::new();
        for p in 0..5 {
            for d in 0..10 {
                for h in 0..10 {
                    for _ in 0..10 {
                        rows.push(row(rows.len(), p, d, h));
                    }
                }
            }
        }
        rows
    }

    fn tree_of(rows: &[ConnectionRow]) -> GroupTree {
        let mut tree = GroupTree::new();
        for r in rows {
            tree.upsert_row(r);
        }
        tree
    }

    fn project(tree: &GroupTree, rows: &[ConnectionRow]) -> Vec<VisibleEntry> {
        let map: HashMap<&str, &ConnectionRow> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
        tree.build_host_projection(&map, &ConnectionFilter::default())
    }

    /// Replay `diff` on `old` the way the model does and return the result.
    fn apply(old: &[VisibleEntry], new: &[VisibleEntry], d: &ProjectionDiff) -> Vec<VisibleEntry> {
        let mut out = old.to_vec();
        for range in &d.removed {
            out.drain(range.clone());
        }
        for step in &d.moved {
            step.apply(&mut out);
        }
        for range in &d.inserted {
            out.splice(range.start..range.start, new[range.clone()].iter().cloned());
        }
        for &i in &d.changed {
            out[i] = new[i].clone();
        }
        out
    }

    fn rows_in(ranges: &[Range<usize>]) -> usize {
        ranges.iter().map(Range::len).sum()
    }

    fn open_everything(tree: &mut GroupTree) {
        for p in 0..5 {
            let pk = format!("proc{p}");
            tree.set_process_expanded(&pk, true);
            for d in 0..10 {
                let dk = format!("d{d}.example");
                tree.set_domain_expanded(&pk, &dk, true);
                for h in 0..10 {
                    tree.set_host_expanded(&pk, &dk, &format!("h{h}.d{d}.example"), true);
                }
            }
        }
    }

    #[test]
    fn identical_projections_have_an_empty_diff() {
        let rows = rows_5k();
        let tree = tree_of(&rows);
        let proj = project(&tree, &rows);
        let d = diff(&proj, &proj);
        assert_eq!(d.touched(), 0);
    }

    #[test]
    fn collapsing_one_domain_of_5k_rows_touches_only_its_descendants() {
        let rows = rows_5k();
        let mut tree = tree_of(&rows);
        open_everything(&mut tree);
        let before = project(&tree, &rows);
        // 5 programs + 50 domains + 500 hosts + 5000 connections.
        assert_eq!(before.len(), 5555);

        tree.toggle_domain("proc2", "d4.example");
        let after = project(&tree, &rows);

        let d = diff(&before, &after);
        // The domain's 10 hosts and 100 connections go; the header changes.
        assert_eq!(rows_in(&d.removed), 110);
        assert_eq!(rows_in(&d.inserted), 0);
        assert_eq!(d.changed.len(), 1);
        assert!(d.touched() <= 110 + 1, "touched {}", d.touched());
        assert_eq!(apply(&before, &after, &d), after);
    }

    #[test]
    fn toggling_one_host_of_5k_rows_is_a_ranged_change_of_its_connections() {
        let rows = rows_5k();
        let mut tree = tree_of(&rows);
        open_everything(&mut tree);
        let before = project(&tree, &rows);

        tree.toggle_host("proc1", "d3.example", "h7.d3.example");
        let after = project(&tree, &rows);

        let d = diff(&before, &after);
        // Its 10 connections go; the host header repaints. No reset.
        assert_eq!(
            (rows_in(&d.removed), rows_in(&d.inserted), d.changed.len()),
            (10, 0, 1)
        );
        assert_eq!(apply(&before, &after, &d), after);

        let back = {
            tree.toggle_host("proc1", "d3.example", "h7.d3.example");
            project(&tree, &rows)
        };
        let d = diff(&after, &back);
        assert_eq!(
            (rows_in(&d.removed), rows_in(&d.inserted), d.changed.len()),
            (0, 10, 1)
        );
    }

    #[test]
    fn expanding_is_the_mirror_image_of_collapsing() {
        let rows = rows_5k();
        let mut tree = tree_of(&rows);
        open_everything(&mut tree);
        tree.set_domain_expanded("proc0", "d0.example", false);
        let before = project(&tree, &rows);
        tree.toggle_domain("proc0", "d0.example");
        let after = project(&tree, &rows);

        let d = diff(&before, &after);
        assert_eq!(
            (rows_in(&d.removed), rows_in(&d.inserted), d.changed.len()),
            (0, 110, 1)
        );
        assert_eq!(apply(&before, &after, &d), after);
    }

    #[test]
    fn a_count_change_in_place_is_a_data_change_not_a_row_change() {
        let mut rows = rows_5k();
        let mut tree = tree_of(&rows);
        open_everything(&mut tree);
        let before = project(&tree, &rows);
        rows[0].action = None; // pending
        tree.upsert_row(&rows[0]);
        let after = project(&tree, &rows);

        let d = diff(&before, &after);
        assert_eq!((rows_in(&d.removed), rows_in(&d.inserted)), (0, 0));
        // program, domain and host headers above row 0 changed counts.
        assert_eq!(d.changed.len(), 3);
        assert_eq!(apply(&before, &after, &d), after);
    }

    #[test]
    fn a_filter_change_replays_exactly() {
        let rows = rows_5k();
        let mut tree = tree_of(&rows);
        open_everything(&mut tree);
        let map: HashMap<&str, &ConnectionRow> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
        let before = tree.build_host_projection(&map, &ConnectionFilter::default());
        let filter = ConnectionFilter::new("h3.d7.example", false);
        let after = tree.build_host_projection(&map, &filter);

        let d = diff(&before, &after);
        assert_eq!(apply(&before, &after, &d), after);
        assert!(d.touched() < before.len() + after.len());
    }

    #[test]
    fn replay_matches_for_every_domain_toggle_in_one_program() {
        let rows = rows_5k();
        let mut tree = tree_of(&rows);
        open_everything(&mut tree);
        let mut current = project(&tree, &rows);
        for d in 0..10 {
            tree.toggle_domain("proc1", &format!("d{d}.example"));
            let next = project(&tree, &rows);
            let step = diff(&current, &next);
            assert_eq!(apply(&current, &next, &step), next);
            current = next;
        }
    }

    /// The app's own projection (program > domain > connection, no host level)
    /// at 5k rows: collapsing a domain removes exactly its 100 connections.
    #[test]
    fn collapsing_one_domain_in_the_apps_projection_of_5k_rows_replays_exactly() {
        let rows = rows_5k();
        let mut tree = tree_of(&rows);
        open_everything(&mut tree);
        let map: HashMap<&str, &ConnectionRow> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
        let before = tree.build_projection(&map, &ConnectionFilter::default());
        // 5 programs + 50 domains + 5000 connections.
        assert_eq!(before.len(), 5055);

        tree.toggle_domain("proc2", "d4.example");
        let after = tree.build_projection(&map, &ConnectionFilter::default());

        let d = diff(&before, &after);
        assert_eq!(
            (rows_in(&d.removed), rows_in(&d.inserted), d.changed.len()),
            (100, 0, 1)
        );
        assert_eq!(apply(&before, &after, &d), after);
    }

    #[test]
    fn two_distant_changes_touch_only_themselves() {
        let rows = rows_5k();
        let mut tree = tree_of(&rows);
        open_everything(&mut tree);
        let before = project(&tree, &rows);
        tree.remove_row("r5");
        tree.remove_row("r4990");
        let after = project(&tree, &rows);
        // Two rows go; six headers above them recount.
        assert_eq!(diff(&before, &after).touched(), 8);
    }

    #[test]
    fn a_group_moving_to_the_top_leaves_the_others_alone() {
        let rows = rows_5k();
        let mut tree = tree_of(&rows);
        open_everything(&mut tree);
        let before = project(&tree, &rows);
        tree.move_to_front(&["r4999".to_string()]);
        let after = project(&tree, &rows);
        // Only the last program's 1111 entries (and, inside it, one domain,
        // host and row) change place.
        let touched = diff(&before, &after).touched();
        assert!(touched <= 1111 + 111 + 11 + 1, "touched {touched}");
    }

    /// Seeded shuffles with removals and insertions: the steps, replayed in
    /// order, always give the new list.
    #[test]
    fn random_reorderings_replay_exactly() {
        let entry = |id: usize| VisibleEntry::Row {
            id: format!("r{id}"),
            process_key: String::new(),
            domain_key: String::new(),
            host_key: None,
        };
        let mut seed = 20261223u64;
        let mut rnd = |n: usize| {
            seed = seed * 48271 % 2_147_483_647;
            seed as usize % n
        };
        let mut current: Vec<VisibleEntry> = (0..40).map(entry).collect();
        let mut next_id = 40;
        for step in 0..2000 {
            let mut next = current.clone();
            for _ in 0..rnd(4) {
                if !next.is_empty() {
                    next.remove(rnd(next.len()));
                }
            }
            for _ in 0..rnd(4) {
                if !next.is_empty() {
                    let from = rnd(next.len());
                    let len = 1 + rnd(4).min(next.len() - from - 1);
                    let block: Vec<_> = next.drain(from..from + len).collect();
                    let to = rnd(next.len() + 1);
                    next.splice(to..to, block);
                }
            }
            for _ in 0..rnd(4) {
                next.insert(rnd(next.len() + 1), entry(next_id));
                next_id += 1;
            }
            let d = diff(&current, &next);
            assert_eq!(apply(&current, &next, &d), next, "step {step}: {d:?}");
            current = next;
        }
    }

    #[test]
    fn a_scattered_change_counts_more_signals_than_are_worth_sending() {
        let rows = rows_5k();
        let mut tree = tree_of(&rows);
        open_everything(&mut tree);
        let before = project(&tree, &rows);
        for id in (0..5000).step_by(7) {
            tree.remove_row(&format!("r{id}"));
        }
        let after = project(&tree, &rows);
        assert!(diff(&before, &after).signals() > MAX_STRUCTURAL_SIGNALS);
    }
}

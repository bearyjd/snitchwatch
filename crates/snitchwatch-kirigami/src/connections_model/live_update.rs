//! Live changes to the grouped list, told to the view as ranged signals so it
//! keeps its scroll position, selection and delegates.

use std::collections::HashSet;

use super::*;

/// Past this many separate `dataChanged` runs, one spanning signal is cheaper
/// for every listener (a view only re-reads the rows it has delegates for).
const MAX_REPAINT_RUNS: usize = 16;

impl qobject::ConnectionsModel {
    /// Apply `msgs` to the grouped view. The model resets for a Clear or
    /// another bridge session (returns true: the reader starts over), and for
    /// a change too scattered for ranged signals.
    pub(super) fn apply_grouped_batch(
        mut self: Pin<&mut Self>,
        msgs: Vec<ServerMessage>,
        source_session: Option<u64>,
    ) -> bool {
        let reset = !self.grouped
            || self.source_session != source_session
            || msgs
                .iter()
                .any(|msg| matches!(msg, ServerMessage::ClearConnectionRows));
        if reset {
            unsafe {
                self.as_mut().begin_reset_model();
            }
        }
        self.as_mut().rust_mut().source_session = source_session;
        // The store, the tree and the collapse state change first; the list
        // (the projection) only changes inside the signals below. Removed rows
        // stay readable until then.
        let mut invalidated = Vec::new();
        let mut written = HashSet::new();
        let mut recompute = false;
        for msg in msgs {
            invalidated.extend(self.research_invalidations(&msg));
            if let ServerMessage::RemoveConnectionRows { ids } = &msg {
                if !reset {
                    let mut rust = self.as_mut().rust_mut();
                    let ConnectionsModelRust {
                        store, collapse, ..
                    } = &mut *rust;
                    store.keep_departing_repeats(ids, |id| {
                        (collapse.repeat_count(id), collapse.last_seen_ms(id))
                    });
                }
            }
            let rewritten = self.as_mut().rust_mut().collapse.rewrite(msg);
            for msg in rewritten {
                invalidated.extend(self.research_invalidations(&msg));
                let mut rust = self.as_mut().rust_mut();
                match &msg {
                    ServerMessage::InsertConnectionRows { rows }
                    | ServerMessage::UpdateConnectionRows { rows } => {
                        written.extend(rows.iter().map(|row| row.id.clone()));
                    }
                    ServerMessage::RemoveConnectionRows { ids } if !reset => {
                        rust.store.keep_departing(ids);
                    }
                    _ => {}
                }
                mirror_into_grouping(&mut rust, &msg);
                revoke_attention(&mut rust, &msg);
                if rust.store.is_incremental() {
                    rust.store.apply_incremental(msg);
                } else {
                    recompute = true;
                    rust.store.apply(msg);
                }
            }
        }
        {
            let mut rust = self.as_mut().rust_mut();
            if recompute && rust.store.is_filtered() {
                rust.store.recompute_visible();
            }
            let ConnectionsModelRust {
                store, collapse, ..
            } = &mut *rust;
            store.prune_prepared_geo(|id| collapse.contains_absorbed(id));
        }
        for id in invalidated {
            self.as_mut().research_row_invalidated(QString::from(&id));
        }
        let new = self.compute_grouped_projection();
        if reset {
            self.as_mut().rust_mut().grouped_projection = new;
            unsafe {
                self.as_mut().end_reset_model();
            }
        } else {
            // A header's rule button depends on the hosts below it, which can
            // change while its counts stay. Told first: the headers drawn now
            // are the ones that need it, new ones are read on insertion.
            self.as_mut().notify_level_rules_changed();
            self.as_mut().apply_live_projection(new, &written);
        }
        self.as_mut().rust_mut().store.forget_departing();
        reset
    }

    /// A projection change the user did not ask for: the view is told before
    /// and after, so it can keep the reader's place.
    pub(super) fn apply_live_projection(
        mut self: Pin<&mut Self>,
        new: Vec<VisibleEntry>,
        written: &HashSet<String>,
    ) {
        self.as_mut().live_update_about_to_apply();
        self.as_mut().apply_projection_diff(new, written);
        self.as_mut().live_update_applied();
    }

    /// Swap the grouped projection for `new` with ranged signals: removals,
    /// moves, insertions, then `dataChanged` for headers whose expand flag or
    /// counts differ and for the rows in `written`.
    pub(super) fn apply_projection_diff(
        mut self: Pin<&mut Self>,
        new: Vec<VisibleEntry>,
        written: &HashSet<String>,
    ) {
        let diff = projection_diff::diff(&self.grouped_projection, &new);
        if diff.signals() > projection_diff::MAX_STRUCTURAL_SIGNALS {
            // Too scattered for ranges. A live update still keeps the reader's
            // place: the list restores it by id after the reset.
            unsafe {
                self.as_mut().begin_reset_model();
            }
            self.as_mut().rust_mut().grouped_projection = new;
            unsafe {
                self.as_mut().end_reset_model();
            }
            return;
        }
        let no_parent = QModelIndex::default();
        for range in &diff.removed {
            unsafe {
                self.as_mut().begin_remove_rows(
                    &no_parent,
                    range.start as i32,
                    (range.end - 1) as i32,
                );
            }
            self.as_mut()
                .rust_mut()
                .grouped_projection
                .drain(range.clone());
            unsafe {
                self.as_mut().end_remove_rows();
            }
        }
        for step in &diff.moved {
            // SAFETY: the diff only yields destinations outside the moved run.
            let accepted = unsafe {
                self.as_mut().begin_move_rows(
                    &no_parent,
                    step.from as i32,
                    (step.from + step.len - 1) as i32,
                    &no_parent,
                    step.to as i32,
                )
            };
            assert!(accepted, "Qt refused the row move {step:?}");
            step.apply(&mut self.as_mut().rust_mut().grouped_projection);
            unsafe {
                self.as_mut().end_move_rows();
            }
        }
        for range in &diff.inserted {
            unsafe {
                self.as_mut().begin_insert_rows(
                    &no_parent,
                    range.start as i32,
                    (range.end - 1) as i32,
                );
            }
            self.as_mut()
                .rust_mut()
                .grouped_projection
                .splice(range.start..range.start, new[range.clone()].iter().cloned());
            unsafe {
                self.as_mut().end_insert_rows();
            }
        }
        let dirty = new.iter().enumerate().filter_map(|(i, entry)| {
            let rewritten = matches!(entry, VisibleEntry::Row { id, .. } if written.contains(id));
            (rewritten || diff.changed.binary_search(&i).is_ok()).then_some(i)
        });
        let mut runs = projection_diff::ranges(dirty);
        if runs.len() > MAX_REPAINT_RUNS {
            runs = runs
                .first()
                .zip(runs.last())
                .map(|(first, last)| first.start..last.end)
                .into_iter()
                .collect();
        }
        self.as_mut().rust_mut().grouped_projection = new;
        for run in runs {
            let top = self.index(run.start as i32, 0, &no_parent);
            let bottom = self.index(run.end as i32 - 1, 0, &no_parent);
            self.as_mut()
                .data_changed(&top, &bottom, &QList::<i32>::default());
        }
    }
}

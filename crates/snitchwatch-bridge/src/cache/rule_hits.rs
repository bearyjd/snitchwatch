//! How often each daemon rule decided a connection (P2.6 Part 1; plan
//! `docs/superpowers/plans/2026-10-08-rule-insights.md`).
//!
//! opensnitchd reports only global `rule_hits` / `rule_misses`. Per-rule
//! counts are derived from `Statistics.events` in its pings, and those are
//! **incomplete by construction**: each ping carries at most
//! `Stats.MaxEvents` matched connections (the oldest are dropped), a batch is
//! emptied before the daemon knows its ping arrived and is never resent,
//! nothing is reported while no bridge is connected, and a `nolog` rule
//! produces no event at all. So every count here is a lower bound, and this
//! state records *when it may have missed events*
//! ([`RuleHits::last_gap_unix_ms`]) instead of pretending to be complete.
//!
//! **Finding the losses.** Within one daemon run, the global `rule_hits`
//! counter grows by exactly one for each rule event the daemon appends
//! (`stats.go` `onConnection`; a `nolog` rule adds to neither, `main.go`
//! `onPacket`). So between two pings, `missing = Δrule_hits − received` is
//! every rule event that never arrived, however it was lost: dropped at the
//! cap (on stock v1.8.0 a missed connection at the cap drops one too; on the
//! fork a miss without an event doesn't, and nothing here depends on which),
//! emptied before a failed ping (`client.go` `ping`), appended between
//! `Serialize`'s unlock and `emptyStats`, or sent while the bridge was away.
//! The first ping of a bridge run only sets the baseline (the counter also
//! covers the time before counting began), unless the run restored a saved
//! baseline (below).
//!
//! `received` is every event of the ping except default-action ones. Stock
//! v1.8.0 appends no event for a connection no rule matched. The
//! bazzite-tower fork (its PR #89) appends one with a marked synthetic rule
//! ([`is_default_action_rule`], E3, plan
//! `2026-10-08-default-applied-events.md`), and it grows `rule_misses`, not
//! `rule_hits`, so counting it would make every default-applied connection
//! look like a lost event. A marked event takes a slot at the cap too: a
//! rule event it pushes out still shows as `missing`, and a marked event
//! pushed out decides no rule's count, so it is no gap. `rule_misses` is not
//! checked against the marked events: it also counts retransmits and other
//! unanswered packets. A gap is noted when:
//!
//! - `missing` is above 0 (events were lost);
//! - the counter went down, or grew by less than the events (`missing`
//!   below 0, impossible within one run), or the daemon's `uptime` dropped:
//!   it restarted, and what happened in between is unknown. The counts are
//!   **kept**;
//! - a restart of the bridge could have lost hits (below);
//! - a counted rule left a committed snapshot without a confirmed
//!   `DELETE_RULE` or an expiry of ours (those drop its count first, and are
//!   no gap): it may come back with its old `created` and no count, so
//!   nothing from before is trusted ([`RuleHits::adopt_snapshot`]);
//! - a bound below was hit, or a rule name was too long to keep.
//!
//! **Which map an event lands in.** An event whose rule the bridge's rule
//! cache knows counts in the main map. Anything else waits in a bounded side
//! map: the bridge's own once-reply names (never in the daemon's list), a
//! rule the cache doesn't know yet, or any event while the cache is
//! `Unknown` (between a daemon stream closing and the next snapshot). A
//! committed snapshot moves the side entries it names into the main map and
//! forgets the rest, and drops main-map names it lacks (a gap, above). A confirmed
//! `DELETE_RULE` drops that name, and so does a temporary rule that expired
//! (`RulesCache::prune_expired`, or a remembered verdict that replaces it
//! before the prune: prompt rules are named deterministically, so a re-made
//! rule would otherwise inherit the old count). **Nothing prunes on
//! `withdraw`**: it runs on every daemon reconnect and would wipe every count.
//! An edit (a confirmed `CHANGE_RULE` under the same name, even with a new
//! action or operator) keeps the count: a count is per name, and only the
//! global `since` says when counting began.
//!
//! Counts restored from the saved file wait the same way (`restored`) until
//! the first committed snapshot says which of them still exist. Until then
//! they are kept out of the wire message but included in what is saved, so
//! a bridge that runs for hours without a daemon doesn't lose its history.
//! Side-map counts are saved too, for the same snapshot to sort: the saved
//! daemon baseline must account for every event counted since it.
//!
//! **Across a bridge restart** (N3, issue #117; plan
//! `2026-10-09-n3-unused-window-from-daemon-counters.md`, whose table this
//! follows). The file keeps the daemon's counters at the last ping counted
//! ([`DaemonBaseline`]) and, from the shutdown save, the time of a clean stop.
//! The daemon pings only when it has new rule hits, and while no bridge is
//! connected they wait in its batch, so the first ping after a restart can
//! account for everything since the last one. At that ping:
//!
//! - **the daemon stayed up** (its start, `now − uptime`, is where it was and
//!   before the last ping counted; neither counter went down): a gap when
//!   `Δrule_hits ≠ received`, as within a run;
//! - **it restarted** (a counter went down, or it started after the last ping
//!   counted): a gap unless the previous run stopped cleanly, the new daemon
//!   started at or after that stop and within [`CLEAN_STOP_WINDOW_MS`] (10
//!   minutes) of it (its start is `now − uptime`), and this ping holds every
//!   hit of the new run (`rule_hits = received`). The daemon pings as it
//!   connects, and that ping can carry `uptime` 0, which can't place the
//!   start: the judgement waits for the first ping with an uptime, counting
//!   the events of the earlier ones toward it (a counter that fell in between
//!   is a gap, as within a run; so is a daemon that started after the first
//!   deferred ping, another run). While it waits the wire shows a gap, and a
//!   save writes that gap with no baseline and no clean stop, so a run that
//!   ends undecided leaves the next one a gap too, and a daemon that never
//!   reports an uptime keeps the gap shown and never saves a baseline: that
//!   fails safe. Hits the old run decided after the last ping counted, until it stopped, are not
//!   recorded or noticed: the documented loss window;
//! - **anything else** (a start that moved without passing the last ping: a
//!   suspend, a clock step) cannot be told apart: a gap.
//!
//! A daemon that stayed up but looks restarted only meets the stricter test,
//! which its old hits fail. Until that first ping the wire shows a
//! provisional gap at the restore (never saved), so nothing reads "Unused"
//! early, and saves keep the restored baseline. A clean stop vouches for one
//! restart only: it is taken out of the file as soon as it is read
//! (`RuleHitsHandle::attach_file`; if that fails, a gap) and only the
//! shutdown save writes one, which, before this run's first ping, is the
//! restored one or none (a run that counted nothing can't vouch for a crash
//! before it, [`RuleHits::to_saved_at_stop`]). All of this is only on the
//! root-only Unix socket ([`RuleHits::trust_daemon_counters`]): over TCP any
//! local process can send that first ping, so a restore there is a gap at
//! once, as is a file with no baseline (version 1).
//!
//! **Residual (#120 item 27, #159).** The window is not a boot id. Two cases
//! it cannot see: a TCP run and a daemon restart both inside the window of
//! the stop, and a real-time clock behind by about the length of the
//! power-off, before NTP syncs (the daemon's start then reads as soon after
//! the stop, and a gap can be hidden).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use snitchwatch_proto::protocol::Event;
use tracing::info;

use crate::cache::rules::MAX_SNAPSHOT_RULES;
use crate::daemon_contract::is_default_action_rule;
use crate::ws_messages::RuleHitWire;

/// Most names waiting for a snapshot at once.
pub const SIDE_MAP_MAX: usize = 1_000;
/// Most rules counted (and saved) at once: the largest snapshot staged.
pub const MAX_TRACKED_RULES: usize = MAX_SNAPSHOT_RULES;
/// A longer rule name (or one with control characters) is not counted, and
/// counts as a gap.
pub const MAX_HIT_NAME_BYTES: usize = 256;
/// How far past now a time may be: a hit time further ahead is taken as now,
/// and the saved file refuses one (`rule_hits_file`).
pub const MAX_FUTURE_SKEW_MS: i64 = 24 * 60 * 60 * 1000;
/// How far apart two estimates of the daemon's start (`now − uptime`) may be
/// for one run: each is up to 2 s late (whole-second `uptime`, and up to 1 s
/// of ping delivery, the daemon's RPC timeout).
const SAME_START_SLACK_MS: i64 = 5_000;
/// How long after its `stoppedUnixMs` a clean stop is still believed: the
/// restarted daemon must have started within this long after the stop (#120
/// item 27, #159; plan `2026-10-14-n3-window-and-hello-race.md`). Past it, a
/// restart is a gap even if the first ping holds every hit: a long power-off
/// is a false gap, accepted, because a missed gap is the costly error.
pub const CLEAN_STOP_WINDOW_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Stat {
    count: u64,
    last_hit_unix_ms: i64,
}

impl Stat {
    fn merge(&mut self, other: Stat) {
        self.count = self.count.saturating_add(other.count);
        self.last_hit_unix_ms = self.last_hit_unix_ms.max(other.last_hit_unix_ms);
    }
}

/// The daemon's counters at a ping the bridge counted, and when.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonBaseline {
    pub ping_unix_ms: i64,
    pub uptime: u64,
    pub rule_hits: u64,
}

/// What is saved between bridge runs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Saved {
    pub since_unix_ms: i64,
    pub last_gap_unix_ms: Option<i64>,
    pub hits: Vec<RuleHitWire>,
    /// The last ping counted with these counts (none over TCP).
    pub daemon: Option<DaemonBaseline>,
    /// Set by the shutdown save only: every event received is in `hits`.
    pub stopped_unix_ms: Option<i64>,
}

/// A restored baseline waiting for the first ping, with the stop status of
/// the run that counted it.
#[derive(Debug, Clone, Copy)]
struct Pending {
    daemon: DaemonBaseline,
    stopped_unix_ms: Option<i64>,
    /// Pings with `uptime` 0 already counted while the judgement waits for
    /// one with an uptime: their events.
    deferred: Option<Deferred>,
}

#[derive(Debug, Clone, Copy)]
struct Deferred {
    received: u64,
    /// Exact losses already reported between deferred pings.
    missing: u64,
    /// When the first of them arrived: a daemon that started after it is
    /// another run than the one that sent it.
    first_ping_unix_ms: i64,
}

/// What one ping showed the bridge never received, for connection history's
/// `upstream-loss` gaps. A lower bound: independent of the WS `Lagged`
/// signal, which measures a slow GUI and not the daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UpstreamLoss {
    /// `max(0, Δrule_hits - received)`.
    pub missing: u64,
    /// A possible daemon restart: a counter reset, lower uptime, or more
    /// events received than the counter grew. The ledger records one
    /// uncertain loss for this signal.
    pub restarted: bool,
    /// The ping before this one: the loss lies after it.
    pub since_ms: Option<i64>,
    /// This ping's own time, which the next ping reports as its `since_ms`.
    pub at_ms: Option<i64>,
    /// This ping's position in the live RuleHits observation sequence. Manual
    /// observations can omit it. It is never saved or serialized.
    pub observation: Option<u64>,
}

/// The counts. Pure: times and the rule cache's membership are passed in.
#[derive(Debug, Default)]
pub struct RuleHits {
    main: BTreeMap<String, Stat>,
    side: BTreeMap<String, Stat>,
    restored: BTreeMap<String, Stat>,
    since_unix_ms: Option<i64>,
    last_gap_unix_ms: Option<i64>,
    last_uptime: Option<u64>,
    /// The daemon's `rule_hits` at the last ping (see the module doc).
    last_rule_hits: Option<u64>,
    /// When the last ping was counted.
    last_ping_unix_ms: Option<i64>,
    observation: u64,
    /// Whether a restart is judged from the daemon's counters.
    trust_daemon_counters: bool,
    /// A restore whose first ping hasn't come yet.
    pending: Option<Pending>,
    /// The gap shown while `pending`; never saved.
    provisional_gap_unix_ms: Option<i64>,
    revision: u64,
}

impl RuleHits {
    /// Counts the events of one ping that carried statistics, with the
    /// daemon's `uptime` and `rule_hits` from the same message. `known` says
    /// whether the rule cache is synced and has that rule. Returns whether
    /// anything a client sees changed.
    pub fn record(
        &mut self,
        events: &[Event],
        uptime: u64,
        rule_hits: u64,
        now_ms: i64,
        known: impl Fn(&str) -> bool,
    ) -> bool {
        self.record_with_loss(events, uptime, rule_hits, now_ms, known)
            .0
    }

    /// [`Self::record`], also saying what the ping showed was never received.
    pub fn record_with_loss(
        &mut self,
        events: &[Event],
        uptime: u64,
        rule_hits: u64,
        now_ms: i64,
        known: impl Fn(&str) -> bool,
    ) -> (bool, UpstreamLoss) {
        let before = self.revision;
        if self.since_unix_ms.is_none() {
            self.since_unix_ms = Some(now_ms);
            self.touch();
        }
        let received = events
            .iter()
            .filter(|event| !event.rule.as_ref().is_some_and(is_default_action_rule))
            .count();
        let (missed, mut loss) = self.missed_events(received, uptime, rule_hits, now_ms);
        if let Some(pending) = self.pending.take() {
            if uptime == 0 {
                // The daemon pings as it connects, before `uptime` reads
                // above 0: its start can't be placed yet. Wait for a ping
                // that can, counting these events toward it. A counter that
                // falls meanwhile is a gap in `missed_events`, as in a run.
                let deferred = Deferred {
                    received: pending
                        .deferred
                        .map_or(0, |d| d.received)
                        .saturating_add(received as u64),
                    missing: pending
                        .deferred
                        .map_or(0, |d| d.missing)
                        .saturating_add(loss.missing),
                    first_ping_unix_ms: pending.deferred.map_or(now_ms, |d| d.first_ping_unix_ms),
                };
                self.pending = Some(Pending {
                    deferred: Some(deferred),
                    ..pending
                });
                // Undecided is a gap, and shown as of this ping.
                self.provisional_gap_unix_ms = Some(now_ms);
                self.touch();
            } else {
                self.provisional_gap_unix_ms = None;
                self.touch();
                let seen = pending.deferred.map_or(0, |d| d.received);
                // The daemon restarted after the deferred ping: its hits since
                // are another run's, and no sum can show what was lost.
                let started_since = pending.deferred.is_some_and(|d| {
                    now_ms.saturating_sub(secs_to_ms(uptime))
                        > d.first_ping_unix_ms.saturating_add(SAME_START_SLACK_MS)
                });
                if started_since {
                    self.note_gap(now_ms);
                } else {
                    let (missed, restored_missing) = restart_missed_hits(
                        pending,
                        seen.saturating_add(received as u64),
                        uptime,
                        rule_hits,
                        now_ms,
                    );
                    if missed {
                        self.note_gap(now_ms);
                    }
                    // This deficit spans the restored baseline and all
                    // deferred pings. Earlier exact losses were sent already.
                    let reported = pending.deferred.map_or(0, |d| d.missing);
                    let unreported = restored_missing.saturating_sub(reported);
                    if unreported > loss.missing {
                        loss.missing = unreported;
                        // Use the live predecessor's key when one exists.
                        loss.since_ms = loss.since_ms.or(Some(pending.daemon.ping_unix_ms));
                    }
                }
            }
        }
        if missed {
            self.note_gap(now_ms);
        }
        for event in events {
            // An empty name is no rule to count, a default-action event's
            // included.
            let Some(rule) = event.rule.as_ref().filter(|rule| !rule.name.is_empty()) else {
                continue;
            };
            let at = if event.unixnano > 0 {
                event.unixnano / 1_000_000
            } else {
                now_ms
            };
            // Too far ahead for the saved file to accept: now.
            let at = if at > now_ms.saturating_add(MAX_FUTURE_SKEW_MS) {
                now_ms
            } else {
                at
            };
            self.count(&rule.name, at, now_ms, known(&rule.name));
        }
        (self.revision != before, loss)
    }

    /// Whether a ping that brought `received` events (all of them, with a
    /// rule or not, except default-action ones) shows events that never
    /// arrived, or a daemon restart; see the module doc. Moves the baselines
    /// to this ping.
    fn missed_events(
        &mut self,
        received: usize,
        uptime: u64,
        rule_hits: u64,
        now_ms: i64,
    ) -> (bool, UpstreamLoss) {
        let since_ms = self.last_ping_unix_ms;
        let uptime_fell = self.last_uptime.is_some_and(|previous| uptime < previous);
        // `Some(None)`: the counter went down.
        let grown = self
            .last_rule_hits
            .map(|previous| rule_hits.checked_sub(previous));
        let reset = grown == Some(None);
        let missed = grown.is_some_and(|g| g.is_none_or(|grown| grown != received as u64));
        let grown = grown.flatten();
        let excess = grown.is_some_and(|grown| grown < received as u64);
        let missing = grown.map_or(0, |grown| grown.saturating_sub(received as u64));
        self.last_uptime = Some(uptime);
        self.last_rule_hits = Some(rule_hits);
        self.last_ping_unix_ms = Some(now_ms);
        self.observation = self
            .observation
            .checked_add(1)
            .expect("ping observation exhausted");
        let loss = UpstreamLoss {
            missing,
            restarted: uptime_fell || reset || excess,
            since_ms,
            at_ms: Some(now_ms),
            observation: Some(self.observation),
        };
        (uptime_fell || missed, loss)
    }

    fn count(&mut self, name: &str, at_ms: i64, now_ms: i64, known: bool) {
        if !keepable_name(name) {
            self.note_gap(now_ms);
            return;
        }
        let hit = Stat {
            count: 1,
            last_hit_unix_ms: at_ms,
        };
        if known {
            if !self.main.contains_key(name) && self.main.len() >= MAX_TRACKED_RULES {
                self.note_gap(now_ms);
                return;
            }
            let waiting = self.side.remove(name);
            let stat = self.main.entry(name.to_string()).or_default();
            if let Some(waiting) = waiting {
                stat.merge(waiting);
            }
            stat.merge(hit);
        } else {
            if !self.side.contains_key(name) && self.side.len() >= SIDE_MAP_MAX {
                self.note_gap(now_ms);
                return;
            }
            self.side.entry(name.to_string()).or_default().merge(hit);
        }
        self.touch();
    }

    /// A new snapshot was committed: `known` is its membership. Counts for
    /// names it lacks are dropped; waiting and restored counts for names it
    /// has move to the main map. Call only on a commit, never on `withdraw`.
    pub fn adopt_snapshot(&mut self, now_ms: i64, known: impl Fn(&str) -> bool) {
        let before = self.main.len();
        self.main.retain(|name, _| known(name));
        let mut changed = self.main.len() != before;
        if changed {
            // A counted rule left the list, and with it its hits. Were it to
            // come back (with its old `created`) it would look as if it had
            // never been hit: nothing from before this moment is trusted.
            self.note_gap(now_ms);
        }
        let waiting = std::mem::take(&mut self.side);
        let restored = std::mem::take(&mut self.restored);
        for (name, stat) in waiting.into_iter().chain(restored) {
            if !known(&name) {
                continue;
            }
            if !self.main.contains_key(&name) && self.main.len() >= MAX_TRACKED_RULES {
                self.note_gap(now_ms);
                continue;
            }
            self.main.entry(name).or_default().merge(stat);
            changed = true;
        }
        if changed {
            self.touch();
        }
    }

    /// A confirmed `DELETE_RULE`.
    pub fn forget(&mut self, name: &str) {
        // Every map, not the first that has it.
        let in_main = self.main.remove(name).is_some();
        let in_side = self.side.remove(name).is_some();
        let in_restored = self.restored.remove(name).is_some();
        if in_main || in_side || in_restored {
            self.touch();
        }
    }

    /// Loads what an earlier run saved. The counts wait for the first
    /// snapshot; the start time is kept. The bridge was down since: with a
    /// saved baseline the daemon is trusted for, the first ping says whether
    /// events were missed (a provisional gap until then); otherwise they may
    /// have been, a gap now.
    pub fn restore(&mut self, saved: Saved, now_ms: i64) {
        self.since_unix_ms = Some(saved.since_unix_ms);
        self.last_gap_unix_ms = saved.last_gap_unix_ms;
        for hit in saved.hits.into_iter().take(MAX_TRACKED_RULES) {
            if !keepable_name(&hit.name) {
                continue;
            }
            self.restored.insert(
                hit.name,
                Stat {
                    count: hit.count,
                    last_hit_unix_ms: hit.last_hit_unix_ms,
                },
            );
        }
        match saved.daemon.filter(|_| self.trust_daemon_counters) {
            Some(daemon) => {
                self.pending = Some(Pending {
                    daemon,
                    stopped_unix_ms: saved.stopped_unix_ms,
                    deferred: None,
                });
                self.provisional_gap_unix_ms = Some(now_ms);
            }
            None => self.note_gap(now_ms),
        }
        self.touch();
    }

    /// What a periodic save writes, or `None` while counting hasn't started:
    /// every count held, so that the baseline saved with them accounts for
    /// every event counted since it. That is the main map, plus the counts
    /// waiting for a snapshot (`side`; the next run's first snapshot sorts
    /// them, as it does the restored ones) and those restored but not yet
    /// checked against one, up to [`MAX_TRACKED_RULES`] (the main map
    /// first). When that limit cuts counts off, no baseline is saved. Never a
    /// clean stop: only [`Self::to_saved_at_stop`] writes one, and a restored
    /// one is consumed when read (`RuleHitsHandle::attach_file`).
    pub fn to_saved(&self) -> Option<Saved> {
        let since_unix_ms = self.since_unix_ms?;
        let mut waiting: BTreeMap<&str, Stat> = BTreeMap::new();
        for (name, stat) in self.side.iter().chain(&self.restored) {
            if !self.main.contains_key(name) {
                waiting.entry(name.as_str()).or_default().merge(*stat);
            }
        }
        let complete = self.main.len() + waiting.len() <= MAX_TRACKED_RULES;
        let counted = self.main.iter().map(|(name, stat)| {
            let mut stat = *stat;
            for more in [self.side.get(name), self.restored.get(name)]
                .into_iter()
                .flatten()
            {
                stat.merge(*more);
            }
            (name.as_str(), stat)
        });
        let hits = counted
            .chain(waiting)
            .take(MAX_TRACKED_RULES)
            .map(|(name, stat)| wire(name, &stat))
            .collect();
        // Pings were counted but the restart is still undecided: the saved
        // baseline can't account for them, so none is saved and the gap is.
        let undecided = self
            .pending
            .is_some_and(|pending| pending.deferred.is_some());
        let daemon = match self.pending {
            // No ping yet: the next run judges from the same one.
            Some(pending) => Some(pending.daemon),
            None => self.last_ping(),
        };
        Some(Saved {
            since_unix_ms,
            last_gap_unix_ms: if undecided {
                self.last_gap_unix_ms()
            } else {
                self.last_gap_unix_ms
            },
            hits,
            daemon: daemon.filter(|_| self.trust_daemon_counters && complete && !undecided),
            stopped_unix_ms: None,
        })
    }

    /// What the shutdown save writes: [`Self::to_saved`], marked as a clean
    /// stop at `now_ms` when the daemon's counters are trusted. While a
    /// restore still waits for its first ping, this run counted nothing: the
    /// baseline and its stop status are still the run's before it (a crash
    /// then stays a crash).
    pub fn to_saved_at_stop(&self, now_ms: i64) -> Option<Saved> {
        let mut saved = self.to_saved()?;
        if self.trust_daemon_counters {
            saved.stopped_unix_ms = match self.pending {
                // Undecided: it vouches for nothing (no baseline either).
                Some(pending) if pending.deferred.is_some() => None,
                Some(pending) => pending.stopped_unix_ms,
                None => Some(now_ms),
            };
        }
        Some(saved)
    }

    /// The restore can't be judged after all (its clean stop couldn't be
    /// consumed): a gap now, and the first ping only sets a baseline.
    pub fn distrust_restart(&mut self, now_ms: i64) {
        if self.pending.take().is_some() {
            self.provisional_gap_unix_ms = None;
            self.touch();
        }
        self.note_gap(now_ms);
    }

    /// The counts clients see, in name order.
    pub fn wire_hits(&self) -> Vec<RuleHitWire> {
        self.main
            .iter()
            .map(|(name, stat)| wire(name, stat))
            .collect()
    }

    /// Whether the daemon's counters judge a bridge restart (and are saved):
    /// only when nothing but the daemon can send them, the root-only Unix
    /// socket. Set before [`Self::restore`].
    pub fn trust_daemon_counters(&mut self, trusted: bool) {
        self.trust_daemon_counters = trusted;
    }

    /// See [`Self::trust_daemon_counters`].
    pub fn daemon_counters_trusted(&self) -> bool {
        self.trust_daemon_counters
    }

    pub fn since_unix_ms(&self) -> Option<i64> {
        self.since_unix_ms
    }

    /// Whether events may be missing from the counts. Never clears, except
    /// that a provisional gap goes when the first ping after a restore
    /// shows nothing was missed.
    pub fn is_lossy(&self) -> bool {
        self.last_gap_unix_ms().is_some()
    }

    /// The latest gap, a provisional one included.
    pub fn last_gap_unix_ms(&self) -> Option<i64> {
        self.last_gap_unix_ms.max(self.provisional_gap_unix_ms)
    }

    fn last_ping(&self) -> Option<DaemonBaseline> {
        Some(DaemonBaseline {
            ping_unix_ms: self.last_ping_unix_ms?,
            uptime: self.last_uptime?,
            rule_hits: self.last_rule_hits?,
        })
    }

    /// Changes whenever [`Self::wire_hits`] or the header fields change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn note_gap(&mut self, now_ms: i64) {
        if self.last_gap_unix_ms != Some(now_ms) {
            self.last_gap_unix_ms = Some(now_ms);
            self.touch();
        }
    }

    fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

/// The first ping after a restore: whether hits may be missing since the
/// previous run's last ping, plus a count when the daemon stayed up.
fn restart_missed_hits(
    pending: Pending,
    received: u64,
    uptime: u64,
    rule_hits: u64,
    now_ms: i64,
) -> (bool, u64) {
    let then = pending.daemon;
    let started_then = then.ping_unix_ms.saturating_sub(secs_to_ms(then.uptime));
    let started_now = now_ms.saturating_sub(secs_to_ms(uptime));
    let restarted = rule_hits < then.rule_hits
        || uptime < then.uptime
        || started_now >= then.ping_unix_ms.saturating_sub(SAME_START_SLACK_MS);
    let clean_stop = pending
        .stopped_unix_ms
        .is_some_and(|stopped| stop_vouches_for(stopped, uptime, started_now));
    let (daemon, missed, missing) = if restarted {
        ("restarted", !clean_stop || rule_hits != received, 0)
    } else if started_now.abs_diff(started_then) <= SAME_START_SLACK_MS.unsigned_abs() {
        let grown = rule_hits - then.rule_hits;
        (
            "stayed up",
            grown != received,
            grown.saturating_sub(received),
        )
    } else {
        ("cannot tell", true, 0)
    };
    info!(
        daemon,
        clean_stop, missed, "rule hit counts: a bridge restart judged from the daemon's counters"
    );
    (missed, missing)
}

/// Whether a clean stop at `stopped` vouches for a daemon that started at
/// `started_now`: at or after the stop, and within [`CLEAN_STOP_WINDOW_MS`] of
/// it. A zero `uptime` (also what a missing one decodes to) places nothing, and
/// a start before the stop (or a clock that stepped back) is not a restart
/// after it: both are a gap.
fn stop_vouches_for(stopped: i64, uptime: u64, started_now: i64) -> bool {
    uptime > 0
        && started_now >= stopped
        && started_now.saturating_sub(stopped) <= CLEAN_STOP_WINDOW_MS
}

fn secs_to_ms(secs: u64) -> i64 {
    i64::try_from(secs)
        .unwrap_or(i64::MAX)
        .saturating_mul(1_000)
}

/// Whether a rule name can be counted and saved: not too long, and no
/// control characters, so the saved file's size is bounded (a control
/// character escapes to six bytes in JSON).
pub fn keepable_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_HIT_NAME_BYTES && !name.chars().any(char::is_control)
}

fn wire(name: &str, stat: &Stat) -> RuleHitWire {
    RuleHitWire {
        name: name.to_string(),
        count: stat.count,
        last_hit_unix_ms: stat.last_hit_unix_ms,
    }
}

#[cfg(test)]
#[path = "rule_hits/loss_tests.rs"]
mod loss_tests;
#[cfg(test)]
#[path = "rule_hits/tests.rs"]
mod tests;

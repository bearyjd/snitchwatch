use std::{collections::VecDeque, time::Instant};

use super::section::CommandCounts;

const DAY_SECS: u64 = 86_400;

pub(crate) enum Command {
    Sent,
    Refused,
    TimedOut,
}

/// One fixed-duration bucket per occupied second. Memory is bounded by the
/// length of the window, independent of the rate at which commands arrive.
pub(crate) struct CommandWindow {
    start: Instant,
    buckets: VecDeque<(u64, CommandCounts)>,
    total: CommandCounts,
}

impl Default for CommandWindow {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            buckets: VecDeque::new(),
            total: CommandCounts::default(),
        }
    }
}

impl CommandWindow {
    pub(crate) fn record(&mut self, command: Command) {
        self.record_at(command, self.start.elapsed().as_secs());
    }

    fn record_at(&mut self, command: Command, now: u64) {
        self.expire(now);
        if self.buckets.back().is_none_or(|(sec, _)| *sec != now) {
            self.buckets.push_back((now, CommandCounts::default()));
        }
        let (_, bucket) = self.buckets.back_mut().expect("current bucket exists");
        let (all, current) = match command {
            Command::Sent => (&mut self.total.sent_24h, &mut bucket.sent_24h),
            Command::Refused => (&mut self.total.refused_24h, &mut bucket.refused_24h),
            Command::TimedOut => (&mut self.total.timed_out_24h, &mut bucket.timed_out_24h),
        };
        *all = all.saturating_add(1);
        *current = current.saturating_add(1);
    }

    fn expire(&mut self, now: u64) {
        while self
            .buckets
            .front()
            .is_some_and(|(sec, _)| now.saturating_sub(*sec) >= DAY_SECS)
        {
            let (_, expired) = self.buckets.pop_front().expect("expired bucket exists");
            self.total.sent_24h = self.total.sent_24h.saturating_sub(expired.sent_24h);
            self.total.refused_24h = self.total.refused_24h.saturating_sub(expired.refused_24h);
            self.total.timed_out_24h = self
                .total
                .timed_out_24h
                .saturating_sub(expired.timed_out_24h);
        }
    }

    pub(crate) fn counts(&mut self) -> CommandCounts {
        self.expire(self.start.elapsed().as_secs());
        self.total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_only_the_previous_86400_monotonic_seconds() {
        let mut window = CommandWindow::default();
        window.record_at(Command::Sent, 0);
        window.record_at(Command::Sent, 0);
        window.record_at(Command::Refused, 1);
        window.record_at(Command::TimedOut, DAY_SECS - 1);
        assert_eq!(window.buckets.len(), 3);
        window.expire(DAY_SECS);
        assert_eq!(
            window.total,
            CommandCounts {
                sent_24h: 0,
                refused_24h: 1,
                timed_out_24h: 1
            }
        );
        window.expire(2 * DAY_SECS);
        assert_eq!(window.total, CommandCounts::default());
    }
}

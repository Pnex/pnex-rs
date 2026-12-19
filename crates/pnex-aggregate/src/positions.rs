//! Where to read again after a crash, and which steps are over, for a log read by
//! partitions.

use std::collections::BTreeMap;

#[derive(Default)]
struct Partition {
    /// Offset after the last event read; none before the first one.
    next: Option<i64>,
    /// Latest event time read.
    high: i64,
    /// Nothing waits behind the last event read.
    caught_up: bool,
    /// First offset read of each step.
    first: BTreeMap<i64, i64>,
}

pub struct Positions {
    step: i64,
    partitions: BTreeMap<i32, Partition>,
}

impl Positions {
    /// Every partition read is declared: one that has not answered yet holds the steps open.
    pub fn new(step_secs: u32, partitions: impl IntoIterator<Item = i32>) -> Self {
        let partitions = partitions.into_iter().map(|p| (p, Partition::default()));
        Self {
            step: i64::from(step_secs),
            partitions: partitions.collect(),
        }
    }

    /// `at`: what [`crate::Aggregator::push`] gave for the event.
    pub fn read(&mut self, partition: i32, offset: i64, at: Option<i64>) {
        let p = self.partitions.entry(partition).or_default();
        p.next = Some(offset + 1);
        p.caught_up = false;
        if let Some(at) = at {
            p.high = p.high.max(at);
            let start = at.div_euclid(self.step) * self.step;
            p.first.entry(start).or_insert(offset);
        }
    }

    /// The broker says that nothing waits in the partition.
    pub fn caught_up(&mut self, partition: i32) {
        self.partitions.entry(partition).or_default().caught_up = true;
    }

    /// The time every partition has been read up to: what [`crate::Aggregator::close`]
    /// takes, less the delay left to late events. A reader that is behind closes nothing
    /// early, whatever the clock says.
    pub fn time(&self, now: i64) -> i64 {
        let reached = |p: &Partition| if p.caught_up { now } else { p.high.min(now) };
        self.partitions.values().map(reached).min().unwrap_or(0)
    }

    /// The offset to read again from, by partition, once the steps before `closed_before`
    /// are written: the first event of a step still open. A partition not read since the
    /// start keeps the position it has.
    pub fn commit(&mut self, closed_before: i64) -> Vec<(i32, i64)> {
        self.partitions
            .iter_mut()
            .filter_map(|(id, p)| {
                p.first = p.first.split_off(&closed_before);
                let open = p.first.values().min();
                Some((*id, open.copied().or(p.next)?))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partition_behind_holds_the_steps() {
        let mut p = Positions::new(60, [0, 1]);
        p.read(0, 0, Some(130));
        assert_eq!(p.time(1000), 0, "the other one has not answered");
        p.read(1, 0, Some(65));
        assert_eq!(p.time(1000), 65);
        p.caught_up(1);
        assert_eq!(p.time(1000), 130);
        p.caught_up(0);
        assert_eq!(p.time(1000), 1000);
        // A clock ahead at the source does not close the present.
        p.read(0, 1, Some(1050));
        assert_eq!(p.time(1000), 1000);
    }

    #[test]
    fn the_position_stays_before_the_open_steps() {
        let mut p = Positions::new(60, [0, 1]);
        for (offset, at) in [(10, 5), (11, 61), (12, 20), (13, 70)] {
            p.read(0, offset, Some(at));
        }
        p.caught_up(1);
        assert_eq!(p.commit(0), [(0, 10)]);
        // 12 is read again and dropped as late: its step is written.
        assert_eq!(p.commit(60), [(0, 11)]);
        assert_eq!(p.commit(120), [(0, 14)]);
        // What cannot count does not hold the position.
        p.read(0, 14, None);
        p.read(1, 40, Some(130));
        assert_eq!(p.commit(120), [(0, 15), (1, 40)]);
    }
}

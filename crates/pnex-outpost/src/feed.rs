//! Follows a source that is not Kafka (live-monitoring.md D1392): one loop, and one [`Feed`]
//! for each kind of source. The server knows the last step it kept; what comes again after a
//! cut and belongs to a step it has counts for nothing.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use pnex_aggregate::Aggregator;
use tokio::runtime::Handle;

use crate::policy::{From, Subscription};
use crate::subscribe::{close, now, Outside, Watch};

pub(crate) const CLOSE_EVERY: Duration = Duration::from_millis(250);
/// What the clock of a source may be ahead of the clock of its broker.
const SKEW_SECS: i64 = 60;

pub(crate) trait Feed {
    type Event;
    fn body(event: &Self::Event) -> &[u8];
    /// The next events, in their order. Waits [`CLOSE_EVERY`] at most: none, an idle source.
    async fn read(&mut self) -> Result<Vec<Self::Event>, String>;
    /// The time of each event just read; none when no open step counts it.
    async fn placed(&mut self, _times: &[Option<i64>]) -> Result<(), String> {
        Ok(())
    }
    /// How much older than those read an event to come may be, in seconds. None: older ones
    /// still come in any order, so no step may end.
    fn late_secs(&self) -> Option<i64> {
        Some(0)
    }
    /// Whether the events read end with the last one of the source: an idle source, and not
    /// a line that is cut.
    async fn all_read(&mut self) -> Result<bool, String>;
    /// The server kept every step that starts before `before`.
    async fn kept(&mut self, _before: i64) -> Result<(), String> {
        Ok(())
    }
}

/// An event sent this long ago at most is a fresh one, with the time to receive it.
const FRESH_SECS: i64 = 5;
/// Only fresh events for this long: what waited in the queue is read.
const FRESH_FOR: Duration = Duration::from_secs(3);

/// The events not answered yet of a queue that gives one again, and keeps no order: what
/// waited there may come after a new one, so no step ends before all of it is read.
pub(crate) struct Held {
    /// What an earlier reader held is back by then.
    ready_at: Instant,
    /// The last event that was not fresh.
    old_at: Instant,
    /// By identifier: what answers it, and its time once it is placed.
    events: HashMap<String, (String, Option<i64>)>,
    just: Vec<String>,
}

impl Held {
    /// `hidden`: how long an event given to an earlier reader stays hidden, in seconds.
    pub(crate) fn new(kept: Option<i64>, hidden: u32) -> Self {
        let resumed = kept.is_some_and(|at| at <= now());
        let wait = if resumed { hidden } else { 0 };
        let ready_at = Instant::now() + Duration::from_secs(wait.into());
        Self {
            ready_at,
            old_at: ready_at,
            events: HashMap::new(),
            just: Vec::new(),
        }
    }

    pub(crate) fn is_ready(&self) -> bool {
        Instant::now() >= self.ready_at
    }

    pub(crate) fn late_secs(&self) -> Option<i64> {
        (self.old_at.elapsed() >= FRESH_FOR).then_some(FRESH_SECS)
    }

    /// Whether the event is a new one: given twice, it counts once. `age`: since it was
    /// sent, in seconds, by the clock of the source.
    pub(crate) fn take(&mut self, id: String, handle: String, age: i64) -> bool {
        if let Some((known, _)) = self.events.get_mut(&id) {
            *known = handle;
            return false;
        }
        if age > FRESH_SECS {
            self.old_at = Instant::now();
        }
        self.events.insert(id.clone(), (handle, None));
        self.just.push(id);
        true
    }

    /// The times of the new events, in their order. Gives back those no step counts.
    pub(crate) fn placed(&mut self, times: &[Option<i64>]) -> Vec<String> {
        let mut over = Vec::new();
        for (id, time) in self.just.drain(..).zip(times) {
            if time.is_none() {
                over.extend(self.events.remove(&id).map(|(handle, _)| handle));
            } else if let Some(event) = self.events.get_mut(&id) {
                event.1 = *time;
            }
        }
        over
    }

    /// The events of the steps that start before `before`: the server has them.
    pub(crate) fn over(&mut self, before: i64) -> Vec<String> {
        let gone = self
            .events
            .extract_if(|_, (_, time)| time.is_some_and(|t| t < before));
        gone.map(|(_, (handle, _))| handle).collect()
    }

    pub(crate) fn len(&self) -> usize {
        self.events.len()
    }
}

/// How long a source hides an event it gave, before it gives it again: an event waits for
/// its step and the one before.
pub(crate) fn hidden_secs(sub: &Subscription) -> u32 {
    2 * (sub.spec.step_secs + sub.grace_secs) + 10
}

/// Start of the first step the server has not kept; none, from the oldest event.
pub(crate) fn begin(sub: &Subscription, out: &impl Outside) -> Result<Option<i64>, String> {
    let step = i64::from(sub.spec.step_secs);
    // The step under way was not followed from its start: its counts would be short.
    let first = (sub.from == From::Now).then(|| (now().div_euclid(step) + 1) * step);
    out.started(first)
}

/// Where to read again a source that keeps its events: an event is received after it
/// happened, so those of a step not kept came after it began.
pub(crate) fn since(sub: &Subscription, kept: i64) -> i64 {
    kept - i64::from(sub.spec.step_secs) - SKEW_SECS
}

/// Follows the source until `stop`. After an error, the next call starts again from the last
/// step the server kept.
// shortcut: after a long stop, the steps of the whole backlog pass one at a time through
// one reader (33 000 events a second measured on JetStream); split by subject if a client
// needs more.
pub(crate) fn follow<F: Feed>(
    sub: &Subscription,
    kept: Option<i64>,
    feed: &mut F,
    out: &impl Outside,
    stop: &AtomicBool,
    runtime: &Handle,
) -> Result<(), String> {
    let step = i64::from(sub.spec.step_secs);
    let over = |time: i64| (time - i64::from(sub.grace_secs)).div_euclid(step) * step;
    let mut sums = Aggregator::new(sub.spec.clone(), kept.unwrap_or(0))?;
    let mut watch = Watch::start(sub, out, kept.unwrap_or(0))?;
    let mut high = 0;
    while !stop.load(Ordering::Relaxed) {
        let read = runtime.block_on(feed.read())?;
        let events: Vec<&[u8]> = read.iter().map(F::body).collect();
        let times = watch.push(&events, &mut sums);
        for at in times.iter().flatten() {
            high = high.max(*at);
        }
        runtime.block_on(feed.placed(&times))?;
        // Read before the question: an event that arrives after the answer is not early.
        let clock = now();
        let late = feed.late_secs();
        let mut time = late.map_or(0, |late| high.min(clock) - late);
        let waits = over(time) <= sums.closed_before() && over(clock) > sums.closed_before();
        if late.is_some() && read.is_empty() && waits && runtime.block_on(feed.all_read())? {
            time = clock;
        }
        let before = sums.closed_before();
        let time = time - i64::from(sub.grace_secs);
        for done in close(&sub.name, &mut sums, &mut watch, time, step) {
            if !out.keep(done) {
                return Ok(());
            }
        }
        if sums.closed_before() > before {
            runtime.block_on(feed.kept(sums.closed_before()))?;
        }
        watch.refresh(sub, out);
    }
    Ok(())
}

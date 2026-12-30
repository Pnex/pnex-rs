//! Follows a source that is not Kafka (live-monitoring.md D1392): one loop, and one [`Feed`]
//! for each kind of source. The server knows the last step it kept; what comes again after a
//! cut and belongs to a step it has counts for nothing.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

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
    /// Whether the events read end with the last one of the source: an idle source, and not
    /// a line that is cut.
    async fn all_read(&mut self) -> Result<bool, String>;
    /// The server kept every step that starts before `before`.
    async fn kept(&mut self, _before: i64) -> Result<(), String> {
        Ok(())
    }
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
        let mut time = high.min(clock);
        let waits = over(time) <= sums.closed_before() && over(clock) > sums.closed_before();
        if read.is_empty() && waits && runtime.block_on(feed.all_read())? {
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

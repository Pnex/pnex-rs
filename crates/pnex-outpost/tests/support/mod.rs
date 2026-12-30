//! What the PneX server does with the steps of a subscription, for the tests of its sources.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use pnex_core::outposts::{OutpostRules, OutpostSeries};
use pnex_outpost::subscribe::Outside;

pub const STEP: i64 = 2;

#[derive(Default)]
pub struct Server {
    pub rows: Mutex<BTreeMap<(i64, String), f64>>,
    pub until: Mutex<Option<i64>>,
    /// Steps taken before the line is cut.
    pub room: Mutex<usize>,
    pub lost: AtomicBool,
}

impl Outside for Server {
    fn keep(&self, step: OutpostSeries) -> bool {
        let mut room = self.room.lock().unwrap();
        if *room == 0 {
            return false;
        }
        *room -= 1;
        let mut until = self.until.lock().unwrap();
        // As the server does: a step already kept changes nothing.
        if until.is_none_or(|u| step.at >= u) {
            *until = Some(step.at + STEP);
            for r in step.rows {
                let key = (step.at, r.entity[0].clone());
                self.rows.lock().unwrap().insert(key, r.values[0].unwrap());
            }
        }
        true
    }
    fn lost(&self, _: Option<i64>) {
        self.lost.store(true, Ordering::Relaxed);
    }
    fn started(&self, first: Option<i64>) -> Result<Option<i64>, String> {
        let mut until = self.until.lock().unwrap();
        *until = until.or(first);
        Ok(*until)
    }
    fn rules(&self, _: Option<&str>, _: Option<i64>) -> Result<Option<OutpostRules>, String> {
        unreachable!("the policy lets no rule run")
    }
    fn watching(&self, _: usize, _: Vec<String>) {}
}

impl Server {
    pub fn total(&self) -> f64 {
        self.rows.lock().unwrap().values().sum()
    }
}

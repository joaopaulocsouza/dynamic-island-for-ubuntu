//! Focus timer. Time is passed in, so it can be tested without sleeping.
use std::time::{Duration, Instant};

pub struct Timer {
    total: Duration,
    left: Duration,
    since: Option<Instant>,
}

impl Timer {
    pub fn new(minutes: u64) -> Self {
        let total = Duration::from_secs(minutes * 60);
        Timer { total, left: total, since: None }
    }
    pub fn running(&self) -> bool {
        self.since.is_some()
    }
    pub fn minutes(&self) -> u64 {
        self.total.as_secs() / 60
    }
    fn remaining(&self, now: Instant) -> Duration {
        self.left.saturating_sub(self.since.map_or(Duration::ZERO, |s| now.duration_since(s)))
    }
    pub fn text(&self) -> String {
        let s = self.remaining(Instant::now()).as_millis().div_ceil(1000);
        format!("{:02}:{:02}", s / 60, s % 60)
    }
    pub fn toggle(&mut self, now: Instant) {
        if self.since.is_some() {
            self.left = self.remaining(now);
            self.since = None;
        } else {
            self.since = Some(now);
        }
    }
    pub fn reset(&mut self) {
        *self = Timer { total: self.total, left: self.total, since: None };
    }
    /// True exactly once, when a running timer reaches zero; it is then reset.
    pub fn finished(&mut self, now: Instant) -> bool {
        let done = self.running() && self.remaining(now).is_zero();
        if done {
            self.reset();
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pause_keeps_time_and_finish_fires_once() {
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        let mut t = Timer::new(5);
        t.toggle(t0);
        t.toggle(at(100));
        assert_eq!(t.remaining(at(9999)).as_secs(), 200);
        t.toggle(at(1000));
        assert!(!t.finished(at(1199)));
        assert!(t.finished(at(1200)));
        assert!(!t.finished(at(1300)) && !t.running());
    }
}

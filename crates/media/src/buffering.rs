//! When a video that is downloaded must wait for more data.
//!
//! `hlsdemux2` stops downloading at a certain amount of data, which may be far below what the
//! pipeline calls 100 %. Waiting for 100 %, as is usual, would then stop the video for a long time
//! or forever.

use std::time::{Duration, Instant};

/// Below this percentage the video stops.
const LOW: i32 = 3;
/// From this percentage it goes on.
const ENOUGH: i32 = 30;
/// It also goes on if the percentage has not grown for this time.
const STALLED: Duration = Duration::from_secs(3);

#[derive(Debug, Default)]
pub struct Buffering {
    percent: Option<i32>,
    /// While the video waits: the highest percentage, and when it was reached.
    waiting: Option<(i32, Instant)>,
}

impl Buffering {
    /// The pipeline says how full it is.
    pub fn update(&mut self, percent: i32, now: Instant) {
        self.percent = Some(percent);
        match &mut self.waiting {
            None if percent < LOW => self.waiting = Some((percent, now)),
            Some(_) if percent >= ENOUGH => self.waiting = None,
            Some(highest) if percent > highest.0 => *highest = (percent, now),
            _ => {}
        }
    }

    /// To be called often: ends a wait that brings nothing more.
    pub fn tick(&mut self, now: Instant) {
        if let Some((percent, since)) = self.waiting
            && percent >= LOW
            && now.saturating_duration_since(since) > STALLED
        {
            self.waiting = None;
        }
    }

    pub fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.percent == Some(0)
    }

    pub fn is_full(&self) -> bool {
        self.percent.is_none_or(|percent| percent >= 100)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut buffering = Buffering::default();
        assert!(!buffering.is_waiting() && buffering.is_full());
        for (percent, waits) in [(50, false), (3, false), (2, true), (29, true), (30, false)] {
            buffering.update(percent, start);
            assert_eq!(buffering.is_waiting(), waits, "{percent}");
        }
        // It grows no more.
        buffering.update(0, at(0));
        buffering.update(10, at(1000));
        buffering.update(8, at(3000));
        buffering.tick(at(3900));
        assert!(buffering.is_waiting());
        buffering.tick(at(4100));
        assert!(!buffering.is_waiting());
        // Without data there is nothing to go on with.
        buffering.update(0, at(5000));
        buffering.tick(at(60_000));
        assert!(buffering.is_waiting() && buffering.is_empty());
    }
}

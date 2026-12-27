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
/// With a fast network this much film is enough: the rest arrives sooner than it is needed.
const FAST_ENOUGH: Duration = Duration::from_secs(1);
/// Seconds of film that a fast network brings in one second.
const FAST: f64 = 1.5;
/// Time needed to measure that.
const MEASURE: Duration = Duration::from_millis(300);
/// It also goes on if the percentage has not grown for this time.
const STALLED: Duration = Duration::from_secs(3);

#[derive(Debug, Default)]
pub struct Buffering {
    percent: Option<i32>,
    /// While the video waits: the highest percentage, and when it was reached.
    waiting: Option<(i32, Instant)>,
    /// While the video waits: the film that was there when it began to arrive, and when.
    first: Option<(Duration, Instant)>,
}

impl Buffering {
    /// The pipeline says how full it is. `level` is the film that is there, if that is known.
    pub fn update(&mut self, percent: i32, level: Option<Duration>, now: Instant) {
        self.percent = Some(percent);
        if self.waiting.is_none() || percent < LOW {
            // Nothing arrives yet, or it was emptied by a movement to another place.
            self.first = None;
        }
        match &mut self.waiting {
            None if percent < LOW => self.waiting = Some((percent, now)),
            Some(_) if percent >= ENOUGH => self.waiting = None,
            Some(highest) if percent > highest.0 => *highest = (percent, now),
            _ => {}
        }
        if self.waiting.is_some() && percent >= LOW && self.is_fast(level, now) {
            self.waiting = None;
        }
    }

    /// Whether so much arrives that it is not necessary to wait for more.
    fn is_fast(&mut self, level: Option<Duration>, now: Instant) -> bool {
        let Some(level) = level else {
            return false;
        };
        let (first, since) = *match &mut self.first {
            Some(first) if first.0 <= level => first,
            first => first.insert((level, now)),
        };
        let time = now.saturating_duration_since(since);
        level >= FAST_ENOUGH
            && time >= MEASURE
            && (level - first).as_secs_f64() >= FAST * time.as_secs_f64()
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
            buffering.update(percent, None, start);
            assert_eq!(buffering.is_waiting(), waits, "{percent}");
        }
        // It grows no more.
        buffering.update(0, None, at(0));
        buffering.update(10, None, at(1000));
        buffering.update(8, None, at(3000));
        buffering.tick(at(3900));
        assert!(buffering.is_waiting());
        buffering.tick(at(4100));
        assert!(!buffering.is_waiting());
        // Without data there is nothing to go on with.
        buffering.update(0, None, at(5000));
        buffering.tick(at(60_000));
        assert!(buffering.is_waiting() && buffering.is_empty());
    }

    #[test]
    fn a_fast_network_needs_less() {
        let start = Instant::now();
        // Film in ms that is there after each 100 ms.
        let waits = |levels: &[u64]| {
            let mut buffering = Buffering::default();
            for (i, level) in levels.iter().enumerate() {
                let now = start + Duration::from_millis(100 * i as u64);
                let percent = (level / 100) as i32;
                buffering.update(percent, Some(Duration::from_millis(*level)), now);
            }
            buffering.is_waiting()
        };
        assert!(waits(&[0, 300, 600, 900]));
        assert!(!waits(&[0, 300, 600, 900, 1200]));
        // As fast as it is used.
        assert!(waits(&[
            0, 100, 200, 300, 400, 500, 600, 700, 800, 900, 1000, 1100
        ]));
        // All at once says nothing about the network.
        assert!(waits(&[0, 1500]));
        // It moves to another place meanwhile.
        assert!(waits(&[200, 400, 600, 0, 1100, 1200]));
    }
}

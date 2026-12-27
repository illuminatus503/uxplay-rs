//! When to play each packet of sound that is not synchronised with the picture (`-vsync no`).
//!
//! A packet is heard some time after it arrives, so that the next one can be late without a
//! break. That time, the margin, is short in a good network. When a packet comes too late it
//! grows at once to what was needed, and when the network has been better for some minutes it
//! goes back slowly, by playing 0.5 % faster, which cannot be heard.
//!
//! Music has no picture to follow, so its margin is long from the beginning.
//!
//! All times are nanoseconds. The transit of a packet is its arrival minus its RTP time: only
//! its changes have a meaning, because the clocks are not related.

use std::collections::VecDeque;

const MS: i64 = 1_000_000;
const SECOND: i64 = 1000 * MS;
/// What a kind of sound allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The margin in a good network.
    min: i64,
    /// The margin until the network is known.
    start: i64,
    /// The largest margin. After a longer stall something is lost, instead of being always late.
    max: i64,
    /// The first packets wait until the sound card is open. This tells whether those that waited
    /// most are not heard, so that the rest is not late.
    correct_beginning: bool,
}

/// The sound of a mirrored screen. The minimum is measured to be what `UxPlay` has, which depends
/// on the sink. The start withstands stalls of 300 ms.
pub const SCREEN: Limits = Limits {
    min: 230 * MS,
    start: 360 * MS,
    max: 600 * MS,
    correct_beginning: true,
};

/// Music. The client itself expects some two seconds. It is better to hear everything.
pub const MUSIC: Limits = Limits {
    min: 1000 * MS,
    start: 1000 * MS,
    max: 2000 * MS,
    correct_beginning: false,
};

/// Time that the decoder and the sound card need.
const PROCESSING: i64 = 15 * MS;
/// Added to the delay that was observed.
const RESERVE: i64 = 40 * MS;
/// Part of the time by which the speed changes: 1/200.
const SLOWNESS: i64 = 200;
/// Differences that are not corrected.
const TOLERANCE: i64 = 5 * MS;
/// The fastest and slowest packets are those of the last three to four of these.
const PERIOD: i64 = 10 * SECOND;
const PERIODS: usize = 4;
/// How long the network must be good before the margin gets shorter: from five to six of these.
const NEED_PERIOD: i64 = 30 * SECOND;
const NEED_PERIODS: usize = 6;
/// How long the beginning lasts, if it may be corrected.
const BEGINNING: i64 = SECOND;
/// If the packets are too late for this time, they are not a burst after a stall: the sender
/// had paused.
const PAUSE: i64 = 100 * MS;

const RATE: i64 = 44_100;

/// Extreme values of the last 30 to 40 seconds.
#[derive(Debug, Clone, Copy)]
struct Period {
    start: i64,
    fastest: i64,
    slowest: i64,
}

#[derive(Debug, Clone, Copy)]
struct Anchor {
    /// Last RTP time, and the samples since the first one.
    rtp: u32,
    samples: i64,
    /// Transit with which a packet would be heard at once.
    offset: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// When it must be heard.
    Play(i64),
    /// It is too late even for the largest margin.
    Drop,
}

#[derive(Debug)]
pub struct Margin {
    anchor: Option<Anchor>,
    periods: VecDeque<Period>,
    limits: Limits,
    /// Margins that were needed in the last minutes, each with the start of its period.
    needs: VecDeque<(i64, i64)>,
    target: i64,
    too_late_since: Option<i64>,
    /// Until when the beginning may be corrected.
    beginning: Option<i64>,
    breaks: u32,
    dropped: u32,
}

impl Margin {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            anchor: None,
            periods: VecDeque::new(),
            needs: VecDeque::new(),
            target: limits.start,
            too_late_since: None,
            beginning: None,
            breaks: 0,
            dropped: 0,
        }
    }

    /// The stream begins again, for example after a seek. What is known of the network stays.
    pub fn restart(&mut self) {
        self.anchor = None;
        self.periods.clear();
        self.too_late_since = None;
    }

    /// Time between the arrival of the fastest packets and their sound.
    pub fn current(&self) -> i64 {
        self.anchor.map_or(self.target, |a| {
            a.offset.saturating_sub(self.fastest().unwrap_or(a.offset))
        })
    }

    /// Breaks and dropped packets since the last time.
    pub fn take_counters(&mut self) -> (u32, u32) {
        (
            std::mem::take(&mut self.breaks),
            std::mem::take(&mut self.dropped),
        )
    }

    fn fastest(&self) -> Option<i64> {
        self.periods.iter().map(|p| p.fastest).min()
    }

    fn observe(&mut self, transit: i64, now: i64) {
        match self.periods.back_mut() {
            Some(period) if now.saturating_sub(period.start) < PERIOD => {
                period.fastest = period.fastest.min(transit);
                period.slowest = period.slowest.max(transit);
            }
            _ => {
                if self.periods.len() >= PERIODS {
                    self.periods.pop_front();
                }
                self.periods.push_back(Period {
                    start: now,
                    fastest: transit,
                    slowest: transit,
                });
            }
        }
        let slowest = self.periods.iter().map(|p| p.slowest).max();
        let late = slowest
            .zip(self.fastest())
            .map_or(0, |(slow, fast)| slow.saturating_sub(fast));
        self.need(late, now);
    }

    /// Notes that packets are `late`, and chooses the margin.
    fn need(&mut self, late: i64, now: i64) {
        let Limits { min, max, .. } = self.limits;
        let needed = late.saturating_add(PROCESSING + RESERVE).clamp(min, max);
        match self.needs.back_mut() {
            Some((start, longest)) if now.saturating_sub(*start) < NEED_PERIOD => {
                *longest = needed.max(*longest);
            }
            last => {
                // Nothing is known at first.
                let first = last.is_none().then_some(self.limits.start);
                if self.needs.len() >= NEED_PERIODS {
                    self.needs.pop_front();
                }
                self.needs
                    .push_back((now, needed.max(first.unwrap_or(needed))));
            }
        }
        self.target = self.needs.iter().map(|n| n.1).max().unwrap_or(needed);
    }

    /// A lost packet arrived `time` after it was missed, and that was too late.
    pub fn resend_needed(&mut self, time: i64, now: i64) {
        self.need(time, now);
        // There was a break anyway.
        let wanted = self.target;
        if let (Some(fastest), Some(anchor)) = (self.fastest(), &mut self.anchor) {
            anchor.offset = anchor.offset.max(fastest.saturating_add(wanted));
        }
    }

    pub fn packet(&mut self, rtp: u32, now: i64) -> Decision {
        let Some(mut anchor) = self.anchor else {
            return self.begin(rtp, now);
        };
        let step = i64::from(rtp.wrapping_sub(anchor.rtp).cast_signed());
        anchor.rtp = rtp;
        anchor.samples = anchor.samples.saturating_add(step);
        let time = nanoseconds(anchor.samples);
        let transit = now.saturating_sub(time);

        if self.beginning.is_some_and(|end| now < end)
            && self
                .fastest()
                .is_some_and(|f| f.saturating_sub(transit) > TOLERANCE)
        {
            return self.begin(rtp, now);
        }
        if anchor.offset.saturating_sub(transit) > self.limits.max + self.limits.min {
            // The RTP time jumped.
            return self.begin(rtp, now);
        }
        if transit > anchor.offset.saturating_sub(PROCESSING) {
            if self.too_late_since.is_none() {
                self.breaks += 1;
            }
            let since = *self.too_late_since.get_or_insert(now);
            let fastest = self.fastest().unwrap_or(transit).min(transit);
            if transit.saturating_sub(fastest) > self.limits.max - PROCESSING {
                if now.saturating_sub(since) >= PAUSE {
                    return self.begin(rtp, now);
                }
                self.dropped += 1;
                self.anchor = Some(anchor);
                return Decision::Drop;
            }
            self.observe(transit, now);
            anchor.offset = fastest.saturating_add(self.target);
        } else {
            self.observe(transit, now);
        }
        self.too_late_since = None;

        let margin = anchor
            .offset
            .saturating_sub(self.fastest().unwrap_or(transit));
        let change = nanoseconds(step.clamp(0, RATE)) / SLOWNESS;
        let excess = margin - self.target;
        if excess > TOLERANCE {
            anchor.offset -= change.min(excess);
        } else if excess < -TOLERANCE {
            anchor.offset += change.min(-excess);
        }
        self.anchor = Some(anchor);
        Decision::Play(time.saturating_add(anchor.offset))
    }

    fn begin(&mut self, rtp: u32, now: i64) -> Decision {
        if self.limits.correct_beginning && self.beginning.is_none() {
            self.beginning = Some(now.saturating_add(BEGINNING));
        }
        self.restart();
        self.observe(now, now);
        let offset = now.saturating_add(self.target);
        self.anchor = Some(Anchor {
            rtp,
            samples: 0,
            offset,
        });
        Decision::Play(offset)
    }
}

fn nanoseconds(samples: i64) -> i64 {
    i64::try_from(i128::from(samples) * i128::from(SECOND) / i128::from(RATE)).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const PACKET: u32 = 480;
    const START: i64 = 1000 * SECOND;

    /// Sends packets for some seconds. `delay` gives the delay of each one, from its time.
    /// Returns the margins at which they were heard, in milliseconds.
    fn send(
        margin: &mut Margin,
        from: f64,
        to: f64,
        delay: impl Fn(f64) -> i64,
    ) -> Vec<Option<i64>> {
        let period = f64::from(PACKET) / RATE as f64;
        let mut last = 0;
        ((from / period) as u32..(to / period) as u32)
            .map(|n| {
                let time = f64::from(n) * period;
                let sent = START + (time * 1e9) as i64;
                // The network keeps the order.
                last = last.max(sent + delay(time) * MS);
                match margin.packet(n.wrapping_mul(PACKET).wrapping_sub(5000), last) {
                    Decision::Play(at) => Some((at - sent) / MS),
                    Decision::Drop => None,
                }
            })
            .collect()
    }

    /// The network stops at second `at`, for so many milliseconds.
    fn stall(at: f64, length: i64) -> impl Fn(f64) -> i64 {
        move |time| {
            let passed = ((time - at) * 1000.0) as i64;
            if time >= at && passed < length {
                length - passed
            } else {
                0
            }
        }
    }

    #[test]
    fn a_good_network() {
        let mut margin = Margin::new(SCREEN);
        let good = |time: f64| (time * 7919.0) as i64 % 40;
        let heard = send(&mut margin, 0.0, 145.0, good);
        assert!(heard.iter().all(|h| (359..=405).contains(&h.unwrap())));
        // After some minutes it is known to be good.
        let heard = send(&mut margin, 145.0, 260.0, good);
        let steps = heard.windows(2).map(|w| w[0].unwrap() - w[1].unwrap());
        assert!(steps.clone().all(|s| s <= 41));
        assert!(margin.current().abs_diff(SCREEN.min) < 10_000_000);
        assert_eq!(margin.take_counters(), (0, 0));
    }

    /// The first stall is not heard either.
    #[test]
    fn the_first_stall() {
        for (limits, stalls) in [(SCREEN, [200, 340]), (MUSIC, [500, 980])] {
            for length in stalls {
                let mut margin = Margin::new(limits);
                send(&mut margin, 0.0, 120.0, stall(100.0, length));
                assert_eq!(margin.take_counters(), (0, 0), "{length}");
            }
        }
        // Music never forgets that it has time.
        let mut margin = Margin::new(MUSIC);
        send(&mut margin, 0.0, 700.0, stall(650.0, 980));
        assert_eq!(margin.take_counters(), (0, 0));
        assert!(margin.current().abs_diff(MUSIC.min) < 60_000_000);
    }

    #[test]
    fn grows_after_a_stall_and_goes_back_slowly() {
        let mut margin = Margin::new(SCREEN);
        send(&mut margin, 0.0, 5.0, stall(4.0, 400));
        assert_eq!(margin.take_counters(), (1, 0));
        let grown = margin.current();
        assert!((450 * MS..=470 * MS).contains(&grown), "{grown}");
        // The same again is not heard, even minutes later.
        send(&mut margin, 5.0, 150.0, stall(140.0, 400));
        assert_eq!(margin.take_counters(), (0, 0));
        assert!(margin.current() >= grown - 15 * MS);
        send(&mut margin, 150.0, 280.0, |_| 0);
        assert!(margin.current() >= grown - 15 * MS);
        // Then the change is gradual.
        let heard = send(&mut margin, 280.0, 460.0, |_| 0);
        let steps = heard.windows(2).map(|w| w[0].unwrap() - w[1].unwrap());
        assert!(steps.clone().all(|s| (0..=1).contains(&s)));
        let end = margin.current();
        assert!((SCREEN.min..=SCREEN.min + 10 * MS).contains(&end), "{end}");
        assert_eq!(margin.take_counters(), (0, 0));
    }

    /// A seek does not make it forget the network.
    #[test]
    fn a_seek_keeps_the_margin() {
        let mut margin = Margin::new(SCREEN);
        send(&mut margin, 0.0, 5.0, stall(4.0, 500));
        margin.take_counters();
        margin.restart();
        send(&mut margin, 6.0, 20.0, stall(15.0, 500));
        assert_eq!(margin.take_counters(), (0, 0));
    }

    #[test]
    fn a_very_long_stall_does_not_delay_the_rest() {
        let mut margin = Margin::new(SCREEN);
        let heard = send(&mut margin, 0.0, 10.0, stall(4.0, 2000));
        let dropped = heard.iter().filter(|h| h.is_none()).count();
        assert!((120..140).contains(&dropped), "{dropped}");
        assert!(heard.iter().flatten().all(|h| *h <= SCREEN.max / MS));
        assert!(margin.current() <= SCREEN.max);
        assert_eq!(margin.take_counters().0, 1);
    }

    /// The sender stops for a minute without saying anything, and the RTP time stands still.
    #[test]
    fn a_pause() {
        let mut margin = Margin::new(SCREEN);
        send(&mut margin, 0.0, 5.0, |_| 0);
        let heard = send(&mut margin, 5.0, 10.0, |_| 60_000);
        assert!(heard.iter().filter(|h| h.is_none()).count() <= 11);
        assert_eq!(heard.last().unwrap().unwrap(), 60_360);
        // A seek jumps to any time.
        margin.restart();
        let expected = START + SCREEN.start;
        assert_eq!(margin.packet(7, START), Decision::Play(expected));
        // And also without saying it.
        assert_eq!(
            margin.packet(1_000_000, START + 10 * MS),
            Decision::Play(expected + 10 * MS)
        );
    }

    /// The sound card needs half a second to open.
    #[test]
    fn the_beginning() {
        for (limits, expected) in [(SCREEN, 360), (MUSIC, 1490)] {
            let mut margin = Margin::new(limits);
            let heard = send(&mut margin, 0.0, 2.0, stall(0.0, 500));
            let last = heard.last().unwrap().unwrap();
            assert!(last.abs_diff(expected) <= 12, "{last}");
            assert_eq!(margin.take_counters(), (0, 0));
        }
    }

    #[test]
    fn slow_resends() {
        let mut margin = Margin::new(SCREEN);
        send(&mut margin, 0.0, 5.0, |_| 0);
        margin.resend_needed(400 * MS, START + 5 * SECOND);
        assert_eq!(margin.current(), 455 * MS);
        send(&mut margin, 5.0, 100.0, |_| 0);
        assert!(margin.current() >= 445 * MS);
        send(&mut margin, 100.0, 300.0, |_| 0);
        assert!(margin.current() <= SCREEN.min + 10 * MS);
    }

    proptest! {
        #[test]
        fn any_packets_are_safe(packets in proptest::collection::vec(
            (any::<u32>(), any::<i64>(), any::<bool>()), 0..200)) {
            let mut margin = Margin::new(SCREEN);
            for (rtp, now, resend) in packets {
                if resend { margin.resend_needed(now, now); }
                margin.packet(rtp, now);
                margin.current();
            }
        }

        /// Whatever the delays are, sound is never kept for more than the largest margin.
        #[test]
        fn never_too_late(delays in proptest::collection::vec(0i64..900, 1..400)) {
            let mut margin = Margin::new(SCREEN);
            let heard = send(&mut margin, 0.0, 20.0, |time| {
                delays[(time * 20.0) as usize % delays.len()]
            });
            prop_assert!(margin.current() <= SCREEN.max + SCREEN.min);
            prop_assert!(heard.iter().flatten().all(|h| *h >= 15));
        }
    }
}

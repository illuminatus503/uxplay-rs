//! Clock synchronisation with the client, which runs an NTP server.
//!
//! Local times are nanoseconds of a monotonic clock. Remote times are nanoseconds since the
//! client booted.

use crate::bytes::be64;

const FROM_1900_TO_1970: u64 = 2_208_988_800;
const SAMPLES: usize = 8;
/// Assumed drift of a clock.
const DRIFT: f64 = 15e-6;
/// Weight of a new sample.
const ALPHA: f64 = 0.05;
/// Samples with a longer round trip are not averaged with the rest.
const MAX_DISTANCE: f64 = 1.5;
/// Resolution of the two clocks.
const PRECISION: f64 = 2e-6;

const SECOND: u128 = 1_000_000_000;

/// Q32.32 seconds to nanoseconds.
fn to_ns(fixed: u64) -> u64 {
    u64::try_from((u128::from(fixed) * SECOND) >> 32).unwrap_or(u64::MAX)
}

fn from_ns(ns: u64) -> u64 {
    let fixed = (u128::from(ns) << 32) / SECOND;
    (fixed & u128::from(u64::MAX)) as u64
}

/// Remote time from a video packet, which counts from the boot of the client.
pub fn remote_time_from_video(raw: u64) -> u64 {
    to_ns(raw)
}

/// Remote time from a timing or audio packet, which also adds the seconds from 1900 to 1970.
pub fn remote_time(raw: u64) -> u64 {
    to_ns(raw.wrapping_sub(FROM_1900_TO_1970 << 32))
}

/// Inverse of [`remote_time`].
pub fn to_raw(remote: u64) -> u64 {
    from_ns(remote).wrapping_add(FROM_1900_TO_1970 << 32)
}

#[derive(Clone, Copy)]
struct Sample {
    offset: i64,
    delay: f64,
    received: u64,
}

/// Estimates `local - remote` from the client's answers.
#[derive(Default)]
pub struct Filter {
    /// Request that waits for an answer: its time, which the client repeats.
    pending: Option<u64>,
    last_sent: u64,
    last_received: u64,
    samples: Vec<Sample>,
    offset: Option<i64>,
}

impl Filter {
    /// The next request. Only the latest one can be answered.
    pub fn request(&mut self, now: u64) -> [u8; 32] {
        let sent = to_raw(now);
        self.pending = Some(sent);
        let mut packet = [0; 32];
        let fields = [
            0x80d2_0007_0000_0000,
            self.last_sent,
            self.last_received,
            sent,
        ];
        for (to, from) in packet
            .iter_mut()
            .zip(fields.into_iter().flat_map(u64::to_be_bytes))
        {
            *to = from;
        }
        packet
    }

    /// Handles an answer that arrived at `now`. Returns the new offset, or `None` if the packet
    /// is not the answer to the last request.
    pub fn response(&mut self, packet: &[u8], now: u64) -> Option<i64> {
        let t1 = be64(packet, 8)?;
        let (t2, t3) = (be64(packet, 16)?, be64(packet, 24)?);
        if self.pending != Some(t1) {
            return None;
        }
        self.pending = None;
        self.last_sent = t3;
        self.last_received = to_raw(now);

        let sent = signed(remote_time(t1));
        let (arrived, left) = (signed(remote_time(t2)), signed(remote_time(t3)));
        let back = signed(now);
        let offset = i128::from(sent) + i128::from(back) - i128::from(arrived) - i128::from(left);
        let round_trip = (back - sent).saturating_sub(left.saturating_sub(arrived));
        if self.samples.len() == SAMPLES {
            self.samples.remove(0);
        }
        self.samples.push(Sample {
            offset: i64::try_from(offset / 2).ok()?,
            delay: (round_trip as f64 / 1e9).max(PRECISION),
            received: now,
        });
        self.update(now)
    }

    fn update(&mut self, now: u64) -> Option<i64> {
        let mut sorted = self.samples.clone();
        sorted.sort_by(|a, b| a.delay.total_cmp(&b.delay));
        let best = *sorted.first()?;
        let mut weight = 1.0;
        let mut dispersion = 0.0;
        for sample in &sorted {
            weight /= 2.0;
            let age = now.saturating_sub(sample.received) as f64 / 1e9;
            dispersion += weight * (2.0 * PRECISION + DRIFT * age);
        }
        let distance = dispersion + best.delay / 2.0;
        self.offset = Some(match self.offset {
            Some(old) if distance <= MAX_DISTANCE => {
                let step = best.offset.saturating_sub(old) as f64 * ALPHA;
                old.saturating_add(step as i64)
            }
            _ => best.offset,
        });
        self.offset
    }
}

fn signed(ns: u64) -> i64 {
    i64::try_from(ns).unwrap_or(i64::MAX)
}

/// The client's answer to a request, for tests.
pub fn answer(request: &[u8], arrived: u64, left: u64) -> Option<[u8; 32]> {
    let mut packet = [0; 32];
    let fields = [
        0x80d3_0007_0000_0000,
        be64(request, 24)?,
        to_raw(arrived),
        to_raw(left),
    ];
    for (to, from) in packet
        .iter_mut()
        .zip(fields.into_iter().flat_map(u64::to_be_bytes))
    {
        *to = from;
    }
    Some(packet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversions() {
        assert_eq!(remote_time_from_video(3 << 31), 1_500_000_000);
        for ns in [0, 1_000_000_007, 86_400_000_000_000] {
            assert!(remote_time(to_raw(ns)).abs_diff(ns) <= 1);
        }
    }

    #[test]
    fn converges_and_prefers_short_delays() {
        let mut filter = Filter::default();
        // The client booted 1000 s before the local clock started.
        let ahead = 1_000_000_000_000u64;
        let mut offset = 0;
        for n in 0..40u64 {
            let now = 50_000_000_000 + n * 250_000_000;
            let request = filter.request(now);
            let slow = if n % 3 == 1 { 80_000_000 } else { 0 };
            let there = now + ahead + 1_000_000 + slow;
            let reply = answer(&request, there, there + 500_000).unwrap();
            let back = now + 2_500_000 + slow;
            offset = filter.response(&reply, back).unwrap();
        }
        assert!((offset + 1_000_000_000_000).abs() < 1_000_000, "{offset}");
    }

    #[test]
    fn unexpected_answers() {
        let mut filter = Filter::default();
        assert_eq!(filter.response(&[0; 32], 5), None);
        let old = filter.request(1_000);
        filter.request(2_000_000);
        let reply = answer(&old, 5, 6).unwrap();
        assert_eq!(filter.response(&reply, 3_000_000), None);
        assert_eq!(filter.response(&reply[..31], 3_000_000), None);
        let request = filter.request(9_000_000);
        let reply = answer(&request, u64::MAX / 8, 0).unwrap();
        filter.response(&reply, 0);
        let request = filter.request(0);
        let mut reply = answer(&request, 5, 6).unwrap();
        reply[16..].fill(0xff);
        filter.response(&reply, u64::MAX);
    }
}

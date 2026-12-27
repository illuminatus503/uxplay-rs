//! Time. All local times are nanoseconds of `CLOCK_MONOTONIC`, the clock that GStreamer uses.

use rustix::time::{ClockId, clock_gettime};
use std::sync::Mutex;

pub fn now() -> u64 {
    let time = clock_gettime(ClockId::Monotonic);
    let seconds = u64::try_from(time.tv_sec).unwrap_or(0);
    let nanos = u64::try_from(time.tv_nsec).unwrap_or(0);
    seconds.saturating_mul(1_000_000_000).saturating_add(nanos)
}

/// Converts the client's times into local ones. Shared by the picture and the sound of a
/// session, which keeps them together.
#[derive(Default)]
pub struct SyncClock(Mutex<State>);

#[derive(Default)]
struct State {
    /// Best estimate of `local - remote`, from the timing packets.
    measured: Option<i64>,
    /// The value in use. It is fixed by the first packet, because a change would be noticed.
    fixed: Option<i64>,
}

/// If the clocks drift apart by more than this, the value in use is replaced.
const MAX_DRIFT: u64 = 100_000_000;

impl SyncClock {
    pub fn set_measured(&self, offset: i64) {
        let mut state = crate::lock(&self.0);
        state.measured = Some(offset);
        if state.fixed.is_some_and(|f| f.abs_diff(offset) > MAX_DRIFT) {
            state.fixed = Some(offset);
        }
    }

    /// Local time of something that happened at `remote` and arrived at `now`.
    pub fn local(&self, remote: u64, now: u64) -> u64 {
        let mut state = crate::lock(&self.0);
        let measured = state.measured;
        let offset = *state
            .fixed
            .get_or_insert_with(|| measured.unwrap_or(difference(now, remote)));
        remote.saturating_add_signed(offset)
    }

    /// Time at the client, if it is known.
    pub fn remote(&self, local: u64) -> Option<u64> {
        let state = crate::lock(&self.0);
        let offset = state.fixed.or(state.measured)?;
        Some(local.saturating_add_signed(offset.checked_neg()?))
    }
}

fn difference(a: u64, b: u64) -> i64 {
    i64::try_from(i128::from(a) - i128::from(b)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets() {
        let clock = SyncClock::default();
        assert_eq!(clock.remote(5), None);
        // Without a measurement, the first packet is taken as if it had just been sent.
        assert_eq!(clock.local(1_000, 5_000), 5_000);
        assert_eq!(clock.local(1_500, 9_000), 5_500);
        // Small corrections would only cause jumps.
        clock.set_measured(3_990);
        assert_eq!(clock.local(1_000, 0), 5_000);
        clock.set_measured(-500_000_000);
        assert_eq!(clock.local(600_000_000, 0), 100_000_000);
        assert_eq!(clock.remote(100_000_000), Some(600_000_000));
        assert!(now() <= now());
    }
}

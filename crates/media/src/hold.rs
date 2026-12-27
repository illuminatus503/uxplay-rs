//! How long the black window stays when there is nothing to show.

use std::time::{Duration, Instant};

/// Everybody has left.
const NO_CLIENT: Duration = Duration::from_millis(300);
/// Only one connection is left, usually the control connection of the mirroring session.
const IDLE: Duration = Duration::from_millis(2500);
/// The client still has the connections of its videos: another one may follow, as after an
/// advertisement.
const AFTER_STOP: Duration = Duration::from_secs(8);
/// A video was asked for.
const LOADING: Duration = Duration::from_secs(25);

/// What the window is for at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// Something is shown.
    Visible,
    /// A video is being prepared, and nothing is shown.
    Loading,
    Nothing,
}

#[derive(Debug)]
pub struct Hold {
    /// Whether it waits forever for the next picture (`-nc`).
    keep: bool,
    used: Use,
    /// Open connections of clients.
    clients: usize,
    /// When the last client left.
    left: Option<Instant>,
    deadline: Option<Instant>,
}

impl Hold {
    pub fn new(keep: bool) -> Self {
        Self {
            keep,
            used: Use::Nothing,
            clients: 0,
            left: None,
            deadline: None,
        }
    }

    /// Returns whether the picture that was there must be removed.
    pub fn set_use(&mut self, used: Use, now: Instant) -> bool {
        if used == self.used {
            return false;
        }
        let before = std::mem::replace(&mut self.used, used);
        self.deadline = match used {
            Use::Visible => None,
            Use::Loading => Some(now + LOADING),
            Use::Nothing => Some(self.end_of_wait(now)),
        };
        before == Use::Visible || used == Use::Nothing
    }

    pub fn set_clients(&mut self, clients: usize, now: Instant) {
        let more = clients > self.clients;
        self.clients = clients;
        self.left = (clients == 0).then_some(now);
        // The session ends a video that is loading if its client does not come back.
        if self.used == Use::Nothing
            && let Some(old) = self.deadline
        {
            let new = self.end_of_wait(now);
            self.deadline = Some(if more { old.max(new) } else { old.min(new) });
        }
    }

    fn end_of_wait(&self, now: Instant) -> Instant {
        match self.clients {
            0 => self.left.unwrap_or(now) + NO_CLIENT,
            1 => now + IDLE,
            _ => now + AFTER_STOP,
        }
    }

    pub fn is_expired(&self, now: Instant) -> bool {
        !self.keep && self.deadline.is_some_and(|deadline| now >= deadline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window with a picture and this number of connections, and a clock in milliseconds.
    fn shown(clients: usize) -> (Hold, impl Fn(u64) -> Instant) {
        let start = Instant::now();
        let mut hold = Hold::new(false);
        hold.set_clients(clients, start);
        hold.set_use(Use::Visible, start);
        (hold, move |ms| start + Duration::from_millis(ms))
    }

    /// Checks that it closes after `ms` and not before.
    fn closes(hold: &Hold, at: &impl Fn(u64) -> Instant, ms: u64) {
        assert!(!hold.is_expired(at(ms - 1)), "too early");
        assert!(hold.is_expired(at(ms)), "too late");
    }

    #[test]
    fn stopped_with_the_connections_of_the_video() {
        let (mut hold, at) = shown(3);
        assert!(!hold.is_expired(at(1_000_000)));
        assert!(hold.set_use(Use::Nothing, at(1000)));
        closes(&hold, &at, 9000);
        // Saying it again does not extend the time.
        assert!(!hold.set_use(Use::Nothing, at(5000)));
        closes(&hold, &at, 9000);
    }

    #[test]
    fn stopped_with_only_the_control_connection() {
        let (mut hold, at) = shown(3);
        hold.set_use(Use::Nothing, at(1000));
        hold.set_clients(2, at(1010));
        hold.set_clients(1, at(1020));
        closes(&hold, &at, 3520);
        // The next video connects in time.
        hold.set_clients(2, at(2000));
        closes(&hold, &at, 10_000);
    }

    #[test]
    fn the_last_client_leaves() {
        let (mut hold, at) = shown(1);
        hold.set_use(Use::Nothing, at(1000));
        hold.set_clients(0, at(1100));
        closes(&hold, &at, 1400);
    }

    /// The video is ended some time after its client, and then the window has waited enough.
    #[test]
    fn the_client_vanished_before() {
        let (mut hold, at) = shown(1);
        hold.set_clients(0, at(1000));
        assert!(!hold.is_expired(at(2499)));
        hold.set_use(Use::Nothing, at(2500));
        assert!(hold.is_expired(at(2500)));
    }

    #[test]
    fn a_video_is_loading() {
        let (mut hold, at) = shown(3);
        assert!(hold.set_use(Use::Loading, at(1000)));
        hold.set_clients(1, at(1500));
        closes(&hold, &at, 26_000);
        // It appears, and the time no longer counts.
        assert!(!hold.set_use(Use::Visible, at(5000)));
        assert!(!hold.is_expired(at(1_000_000)));
        // Another one fails.
        hold.set_use(Use::Loading, at(6000));
        hold.set_use(Use::Nothing, at(7000));
        closes(&hold, &at, 9500);
    }

    #[test]
    fn keep() {
        let start = Instant::now();
        let mut hold = Hold::new(true);
        hold.set_use(Use::Visible, start);
        hold.set_use(Use::Nothing, start);
        assert!(!hold.is_expired(start + Duration::from_secs(1000)));
    }
}

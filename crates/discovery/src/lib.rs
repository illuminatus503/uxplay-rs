//! Announces the receiver with DNS-SD, so that clients find it.
//!
//! Avahi does it if it is running, because two responders on one host disturb each other.
//! Otherwise there is a small one of our own. Without a network or D-Bus nothing fails: it is
//! tried again until it works.

mod avahi;

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tracing::{debug, info, warn};

/// How often the announcement is checked, and tried again if it failed.
const CHECK: Duration = Duration::from_secs(5);
/// How long [`Announcement::hide`] lasts.
const HIDDEN: Duration = Duration::from_secs(4);
/// Names tried when another device has the same one.
const MAX_NAMES: u32 = 9;

/// One service, such as "Living room" of type "_airplay._tcp".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub name: String,
    pub kind: &'static str,
    pub port: u16,
    pub txt: Vec<(&'static str, String)>,
}

impl Service {
    /// The name for a number of attempt: "Name", "Name #2"...
    fn name_for(&self, attempt: u32) -> String {
        if attempt < 2 {
            self.name.clone()
        } else {
            format!("{} #{attempt}", self.name)
        }
    }

    fn txt_items(&self) -> Vec<Vec<u8>> {
        let item = |(key, value): &(&str, String)| format!("{key}={value}").into_bytes();
        self.txt.iter().map(item).collect()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("D-Bus: {0}")]
    Bus(#[from] zbus::Error),
    #[error("mDNS: {0}")]
    Mdns(#[from] mdns_sd::Error),
    #[error("another device has this name")]
    Collision,
    #[error("Avahi could not announce the services")]
    Failed,
}

/// Keeps the services announced until it is dropped.
pub struct Announcement {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Announcement {
    /// `host` is used only without Avahi. It must not be the name of the computer: if Avahi is
    /// running after all, for example out of our reach, it would take that for a conflict and
    /// give the computer another name.
    pub fn start(services: Vec<Service>, host: String) -> std::io::Result<Self> {
        let (stop, stopped) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("discovery".into())
            .spawn(move || {
                let mut announcer = Announcer::new(services, host);
                loop {
                    announcer.check();
                    match stopped.recv_timeout(CHECK) {
                        Ok(()) => {
                            info!("not announced for {} s", HIDDEN.as_secs());
                            announcer.active = Active::None;
                            let wait = stopped.recv_timeout(HIDDEN);
                            if wait == Err(RecvTimeoutError::Disconnected) {
                                break;
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })?;
        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    /// Disappears for a moment, so that clients stop using this receiver.
    pub fn hide(&self) {
        if let Some(stop) = &self.stop {
            let _ = stop.send(());
        }
    }
}

impl Drop for Announcement {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

enum Active {
    None,
    Avahi(avahi::Group),
    Own { _responder: Own },
}

struct Announcer {
    services: Vec<Service>,
    host: String,
    active: Active,
    attempt: u32,
    /// Whether the user already knows that it does not work.
    warned: bool,
}

impl Announcer {
    fn new(services: Vec<Service>, host: String) -> Self {
        Self {
            services,
            host,
            active: Active::None,
            attempt: 1,
            warned: false,
        }
    }

    fn check(&mut self) {
        match &self.active {
            // Avahi may have been started since.
            Active::Own { .. } if !avahi::is_running() => return,
            Active::Own { .. } => info!("Avahi is running now"),
            Active::Avahi(group) => match group.check() {
                Ok(()) => return,
                Err(Error::Collision) if self.attempt < MAX_NAMES => {
                    self.attempt += 1;
                    warn!(
                        "another device has the same name: using number {}",
                        self.attempt
                    );
                }
                // Usually because Avahi was restarted.
                Err(error) => debug!("the announcement was lost: {error}"),
            },
            Active::None => {}
        }
        self.active = Active::None;
        loop {
            match avahi::Group::announce(&self.services, self.attempt) {
                Ok(group) => {
                    info!("announced through Avahi");
                    self.active = Active::Avahi(group);
                    self.warned = false;
                    return;
                }
                // Another service of this computer has the name.
                Err(Error::Collision) if self.attempt < MAX_NAMES => self.attempt += 1,
                Err(error) => {
                    debug!("Avahi: {error}");
                    break;
                }
            }
        }
        if avahi::is_running() {
            // It only failed now: two responders would disturb each other.
            return;
        }
        match Own::announce(&self.services, &self.host) {
            Ok(own) => {
                info!("announced without Avahi");
                self.active = Active::Own { _responder: own };
            }
            Err(error) if !self.warned => {
                self.warned = true;
                warn!("clients cannot find this receiver: {error}");
            }
            Err(_) => {}
        }
    }
}

/// Our own responder.
struct Own(mdns_sd::ServiceDaemon);

impl Own {
    fn announce(services: &[Service], host: &str) -> Result<Self, Error> {
        let own = Self(mdns_sd::ServiceDaemon::new()?);
        for service in services {
            let info = mdns_sd::ServiceInfo::new(
                &format!("{}.local.", service.kind),
                &service.name,
                &format!("{host}.local."),
                "",
                service.port,
                service.txt.as_slice(),
            )?;
            own.0.register(info.enable_addr_auto())?;
        }
        Ok(own)
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        // It says goodbye to the clients before it ends.
        if let Ok(done) = self.0.shutdown() {
            let _ = done.recv_timeout(Duration::from_secs(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_records() {
        let service = Service {
            name: "Prueba".into(),
            kind: "_airplay._tcp",
            port: 7300,
            txt: vec![("a", "1".into()), ("pw", "false".into())],
        };
        assert_eq!(service.name_for(1), "Prueba");
        assert_eq!(service.name_for(2), "Prueba #2");
        assert_eq!(service.txt_items(), [b"a=1".to_vec(), b"pw=false".to_vec()]);
    }

    /// Whatever there is on this machine, stopping is quick and nothing panics.
    #[test]
    fn stops() {
        let start = std::time::Instant::now();
        drop(Announcement::start(Vec::new(), "prueba".into()).unwrap());
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}

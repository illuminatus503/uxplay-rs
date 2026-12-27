//! Decisions about clients, and the files that are kept about them.

use crate::cli::{Location, Settings};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{info, warn};
use uxplay_protocol::pairing::Identity;
use uxplay_protocol::service::DeviceId;
use uxplay_server::player::{Client, Host};

/// The file that tells `uxplay-beacon.py` of UxPlay which port to announce with Bluetooth. It is
/// removed when this is dropped.
pub struct Beacon(PathBuf);

impl Beacon {
    pub fn write(location: &Location, port: u16) -> Result<Self, String> {
        let file = resolve(location, ".uxplay.ble")?;
        let mut data = port.to_le_bytes().to_vec();
        data.extend(std::process::id().to_le_bytes());
        // The script checks that the process still has this name.
        data.extend(std::env::args().next().unwrap_or_default().into_bytes());
        fs::write(&file, data).map_err(|error| format!("{}: {error}", file.display()))?;
        info!("data for the Bluetooth beacon in {}", file.display());
        Ok(Self(file))
    }
}

impl Drop for Beacon {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// The usual file, if the option names none.
fn resolve(location: &Location, name: &str) -> Result<PathBuf, String> {
    match location {
        Location::File(file) => Ok(file.clone()),
        Location::Default => {
            let home = std::env::home_dir().filter(|home| !home.as_os_str().is_empty());
            let home = home.ok_or_else(|| format!("there is no home directory for {name}"))?;
            Ok(home.join(name))
        }
    }
}

pub struct Gate {
    restrict: bool,
    allowed: Vec<String>,
    blocked: Vec<String>,
    /// Keys of the clients that typed the PIN once, and where they are kept. Without a file,
    /// every key is accepted, as in UxPlay.
    register: Option<(PathBuf, Mutex<Vec<String>>)>,
    dacp: Option<PathBuf>,
    /// Called when a client should stop using this receiver.
    release: Box<dyn Fn() + Send + Sync>,
}

impl Gate {
    pub fn new(settings: &Settings) -> Result<Self, String> {
        let register = settings.register.as_ref().map(|location| {
            let file = resolve(location, ".uxplay.register")?;
            let text = fs::read_to_string(&file).unwrap_or_default();
            let key = |line: &str| line.split(',').next().map(str::to_owned);
            let keys: Vec<String> = text.lines().filter_map(key).collect();
            info!("{} registered clients in {}", keys.len(), file.display());
            Ok::<_, String>((file, Mutex::new(keys)))
        });
        let dacp = settings.dacp.as_ref().map(|l| resolve(l, ".uxplay.dacp"));
        Ok(Self {
            restrict: settings.restrict,
            allowed: settings.allowed.clone(),
            blocked: settings.blocked.clone(),
            register: register.transpose()?,
            dacp: dacp.transpose()?,
            release: Box::new(|| {}),
        })
    }

    pub fn on_release(mut self, release: impl Fn() + Send + Sync + 'static) -> Self {
        self.release = Box::new(release);
        self
    }
}

impl Host for Gate {
    fn release_client(&self) {
        (self.release)();
    }

    fn admit(&self, client: &Client) -> bool {
        let listed = |list: &[String]| {
            list.iter()
                .any(|id| id.eq_ignore_ascii_case(&client.device_id))
        };
        !listed(&self.blocked) && (!self.restrict || listed(&self.allowed))
    }

    fn show_pin(&self, pin: &str) {
        println!("\n    +----------------+\n    |   PIN:  {pin:<6} |\n    +----------------+\n");
    }

    fn is_registered(&self, key: &str) -> bool {
        self.register.as_ref().is_none_or(|(_, keys)| {
            let keys = keys.lock().unwrap_or_else(PoisonError::into_inner);
            keys.iter().any(|known| known == key)
        })
    }

    fn register(&self, key: &str, client: &Client) {
        let Some((file, keys)) = &self.register else {
            return;
        };
        if self.is_registered(key) {
            return;
        }
        keys.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(key.to_owned());
        // One line each: the name comes from the client.
        let clean = |text: &str| text.replace(|c: char| c.is_control() || c == ',', " ");
        let (id, name) = (clean(&client.device_id), clean(&client.name));
        let line = format!("{key},{},{id},{name}\n", date(SystemTime::now()));
        let result = OpenOptions::new()
            .create(true)
            .append(true)
            .open(file)
            .and_then(|mut file| file.write_all(line.as_bytes()));
        match result {
            Ok(()) => info!("a client was registered"),
            Err(error) => warn!("cannot write {}: {error}", file.display()),
        }
    }

    fn remote_control(&self, ids: Option<(&str, &str)>) {
        let Some(file) = &self.dacp else {
            return;
        };
        let result = match ids {
            Some((dacp, remote)) => fs::write(file, format!("{dacp}\n{remote}\n")),
            None => fs::remove_file(file),
        };
        if let Err(error) = result {
            warn!("{}: {error}", file.display());
        }
    }
}

/// UTC date and time like "2026-01-31 12:00:00".
fn date(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let (days, seconds) = (seconds / 86_400, seconds % 86_400);
    // Howard Hinnant's algorithm. Years begin in March.
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    let (hour, minute, second) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
}

/// The key of the receiver: from its file, which is created if needed, or from the device id.
pub fn identity(location: Option<&Location>, device: DeviceId) -> Result<Identity, String> {
    let Some(location) = location else {
        return Ok(Identity::from_device_id(&device.to_string()));
    };
    let file = resolve(location, ".uxplay.pem")?;
    if let Ok(text) = fs::read_to_string(&file)
        && !text.is_empty()
    {
        return Identity::from_pem(&text)
            .ok_or_else(|| format!("{} does not contain an Ed25519 key", file.display()));
    }
    let new = Identity::random().map_err(|error| error.to_string())?;
    let pem = new.to_pem().ok_or("cannot encode the key")?;
    write_private(&file, &pem).map_err(|error| format!("{}: {error}", file.display()))?;
    info!("new key in {}", file.display());
    Ok(new)
}

fn write_private(file: &Path, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options.create(true).write(true).truncate(true).mode(0o600);
    options.open(file)?.write_all(text.as_bytes())
}

/// Address of the first network interface that has one.
pub fn system_mac() -> Option<DeviceId> {
    let interfaces = fs::read_dir("/sys/class/net").ok()?;
    let read = |path: PathBuf, name: &str| {
        let text = fs::read_to_string(path.join(name)).ok()?;
        Some(text.trim().to_owned())
    };
    let mut found: Vec<(u32, DeviceId)> = interfaces
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let id: DeviceId = read(path.clone(), "address")?.parse().ok()?;
            let index = read(path, "ifindex")?.parse().ok()?;
            (id.0 != [0; 6]).then_some((index, id))
        })
        .collect();
    found.sort_by_key(|(index, _)| *index);
    found.first().map(|(_, id)| *id)
}

/// A random address, marked as locally administered.
pub fn random_mac() -> Result<DeviceId, String> {
    let mut bytes = [0; 6];
    getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
    bytes[0] = (bytes[0] & !1) | 2;
    Ok(DeviceId(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn dates() {
        let at = |seconds| date(UNIX_EPOCH + Duration::from_secs(seconds));
        assert_eq!(at(0), "1970-01-01 00:00:00");
        assert_eq!(at(951_782_400), "2000-02-29 00:00:00");
        assert_eq!(at(1_798_761_599), "2026-12-31 23:59:59");
    }

    #[test]
    fn admission() {
        let settings = |restrict, allowed: &[&str], blocked: &[&str]| {
            let list = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect();
            Gate::new(&Settings {
                restrict,
                allowed: list(allowed),
                blocked: list(blocked),
                ..Settings::default()
            })
            .unwrap()
        };
        let client = Client {
            device_id: "AA:BB:CC:00:00:01".into(),
            ..Client::default()
        };
        assert!(settings(false, &[], &[]).admit(&client));
        assert!(!settings(true, &[], &[]).admit(&client));
        assert!(settings(true, &["aa:bb:cc:00:00:01"], &[]).admit(&client));
        assert!(!settings(false, &[], &["AA:BB:CC:00:00:01"]).admit(&client));
    }

    #[test]
    fn files() {
        use std::os::unix::fs::PermissionsExt;
        let name = format!("uxplay-rs-test-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        let settings = Settings {
            register: Some(Location::File(folder.join("register"))),
            dacp: Some(Location::File(folder.join("dacp"))),
            ..Settings::default()
        };
        let gate = Gate::new(&settings).unwrap();
        assert!(!gate.is_registered("KEY"));
        let client = Client {
            name: "One,\ntwo".into(),
            ..Client::default()
        };
        gate.register("KEY", &client);
        gate.register("KEY", &client);
        let text = fs::read_to_string(folder.join("register")).unwrap();
        assert!(text.starts_with("KEY,") && text.ends_with(",One  two\n"));
        assert_eq!(text.lines().count(), 1);
        assert!(Gate::new(&settings).unwrap().is_registered("KEY"));

        gate.remote_control(Some(("A", "1")));
        assert_eq!(fs::read_to_string(folder.join("dacp")).unwrap(), "A\n1\n");
        gate.remote_control(None);
        assert!(!folder.join("dacp").exists());

        let beacon = Beacon::write(&Location::File(folder.join("ble")), 0x1234).unwrap();
        let data = fs::read(folder.join("ble")).unwrap();
        assert_eq!(data[..2], [0x34, 0x12]);
        assert_eq!(data[2..6], std::process::id().to_le_bytes());
        assert!(data.len() > 6);
        drop(beacon);
        assert!(!folder.join("ble").exists());

        let key = Location::File(folder.join("key"));
        let id = DeviceId([2, 0, 0, 0, 0, 1]);
        let first = identity(Some(&key), id).unwrap().public_key();
        assert_eq!(identity(Some(&key), id).unwrap().public_key(), first);
        let mode = fs::metadata(folder.join("key")).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);
        fs::remove_dir_all(folder).unwrap();
    }
}

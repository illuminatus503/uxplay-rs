//! The whole program, as a user starts it. It is announced on the network for a moment, with a
//! name that begins with "Prueba".

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead, BufReader, Read};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};
use uxplay_testclient::{Pairing, Phone};

struct Program {
    child: Child,
    address: SocketAddr,
}

fn command(options: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_uxplay-rs"));
    command
        .args(["-rc", "/dev/null"])
        .args(options)
        .env_remove("RUST_LOG");
    command
}

/// The first of three ports that nobody uses.
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(7300);
    loop {
        let port = NEXT.fetch_add(5, Ordering::Relaxed);
        assert!(port < 7400, "all ports are in use");
        let any = Ipv4Addr::UNSPECIFIED;
        let is_free = |p| TcpListener::bind((any, p)).is_ok() && UdpSocket::bind((any, p)).is_ok();
        if (port..port + 3).all(is_free) {
            return port;
        }
    }
}

fn start(name: &str, last: u8, options: &[&str]) -> Program {
    let port = free_port();
    let (mac, port_text) = (format!("02:00:00:00:73:{last:02x}"), port.to_string());
    let mut all = vec!["-n", name, "-nh", "-m", &mac, "-p", &port_text];
    all.extend(["-vs", "fakesink", "-as", "fakesink"]);
    all.extend(options);
    let mut child = command(&all).stderr(Stdio::piped()).spawn().unwrap();
    let mut output = BufReader::new(child.stderr.take().unwrap());
    let mut seen = String::new();
    while !seen.contains("listening on port") {
        assert!(output.read_line(&mut seen).unwrap() > 0, "it ended: {seen}");
    }
    // Somebody must read the rest, or the program would stop at a full pipe.
    std::thread::spawn(move || output.read_to_end(&mut Vec::new()));
    Program {
        child,
        address: SocketAddr::from(([127, 0, 0, 1], port + 1)),
    }
}

impl Program {
    /// Asks it to end, like Ctrl+C or systemd. It must do so quickly and without an error.
    fn stop(mut self) {
        let pid = self.child.id().to_string();
        let kill = Command::new("kill").args(["-TERM", &pid]).status();
        assert!(kill.unwrap().success());
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "{status}");
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "it does not end");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Two receivers at the same time, one of them without videos.
#[test]
fn two_receivers() {
    let one = start("Prueba uno", 0x61, &["-hls", "-vsync", "no"]);
    let two = start("Prueba dos", 0x62, &[]);
    let features = |program: &Program| {
        let mut phone = uxplay_testclient::Connection::rtsp(program.address);
        let info = phone.request("GET", "/info").plist();
        info["features"].as_unsigned_integer().unwrap()
    };
    assert_eq!((features(&one), features(&two)), (0x527F_FEF7, 0x527F_FEE6));
    let mut phones = Vec::new();
    for program in [&one, &two] {
        let mut phone = Phone::connect_again(program.address, true);
        let screen = phone.start_mirror();
        phones.push((phone, screen));
    }
    // With clients connected.
    one.stop();
    two.stop();
    drop(phones);
}

/// Legacy pairing, which iPhones do although it is not asked for.
#[test]
fn pairing() {
    let program = start("Prueba tres", 0x63, &["-hls"]);
    let mut phone = Phone::connect(program.address, Pairing::Legacy, true);
    drop(phone.start_mirror());
    program.stop();
}

#[test]
fn errors() {
    let fails = |options: &[&str], text: &str| {
        let output = command(options).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{options:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(text), "{error}");
    };
    fails(&["-mp4"], "not available");
    fails(&["-wrong"], "unknown option -wrong");
    fails(&["-vs", "nosuchsink"], "nosuchsink");
}

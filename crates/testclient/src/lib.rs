//! A simulated iPhone: it speaks the client's side of the protocol over real sockets.
//!
//! It is test code: any surprise is a panic, which makes the test fail.

use plist::{Dictionary, Value};
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use uxplay_protocol::crypto::Key;
use uxplay_protocol::http::{Protocol, Request};
use uxplay_protocol::mirror::client::Encoder;
use uxplay_protocol::plists::{dictionary, parse_dictionary, to_binary};
use uxplay_protocol::{audio, ntp, pairing};

pub const AGENT: &str = "AirPlay/980.77.1";
pub const BINARY: &str = "application/x-apple-binary-plist";

const TIMEOUT: Duration = Duration::from_secs(5);

/// Nanoseconds since the simulated phone booted: 1000 s before the start of the test.
pub fn uptime() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(Instant::now);
    1_000_000_000_000 + u64::try_from(start.elapsed().as_nanos()).unwrap()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_lowercase()).map(String::as_str)
    }

    pub fn plist(&self) -> Dictionary {
        parse_dictionary(&self.body).expect("a property list")
    }

    pub fn text(&self) -> String {
        String::from_utf8(self.body.clone()).unwrap()
    }
}

/// One connection.
pub struct Connection {
    stream: TcpStream,
    data: Vec<u8>,
    cseq: Option<u32>,
    /// RTSP also without CSeq: how an iPhone pairs a connection for videos.
    pairing: bool,
    headers: Vec<(String, String)>,
}

impl Connection {
    pub fn open(server: SocketAddr) -> Self {
        let stream = TcpStream::connect(server).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        stream.set_nodelay(true).unwrap();
        Self {
            stream,
            data: Vec::new(),
            cseq: None,
            pairing: false,
            headers: Vec::new(),
        }
    }

    /// Connection for mirroring or music.
    pub fn rtsp(server: SocketAddr) -> Self {
        Self {
            cseq: Some(0),
            ..Self::open(server)
        }
        .with("Active-Remote", "123456")
        .with("DACP-ID", "ABCDEF")
    }

    /// Connection for the control of a video.
    pub fn airplay(server: SocketAddr, session_id: &str) -> Self {
        Self::open(server).with("X-Apple-Session-ID", session_id)
    }

    /// Adds a header to all requests.
    #[must_use]
    pub fn with(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn send(&mut self, method: &str, target: &str, kind: Option<&str>, body: Vec<u8>) {
        let protocol = if self.cseq.is_some() || self.pairing {
            Protocol::Rtsp
        } else {
            Protocol::Http
        };
        let mut request = Request::new(method, target, protocol).with_header("User-Agent", AGENT);
        if let Some(cseq) = &mut self.cseq {
            *cseq += 1;
            request = request.with_header("CSeq", &cseq.to_string());
        }
        for (name, value) in &self.headers {
            request = request.with_header(name, value);
        }
        if let Some(kind) = kind {
            request = request.with_header("Content-Type", kind);
        }
        self.raw(&request.with_body(body).encode());
    }

    pub fn raw(&mut self, data: &[u8]) {
        self.stream.write_all(data).unwrap();
    }

    /// Like [`Connection::raw`], when the server may already have closed the connection.
    pub fn try_raw(&mut self, data: &[u8]) {
        let _ = self.stream.write_all(data);
    }

    /// Next message: a reply, or a request on a reversed connection. Its first line, headers and
    /// body. `None` if the server closed the connection.
    pub fn message(&mut self) -> Option<(String, HashMap<String, String>, Vec<u8>)> {
        loop {
            if let Some(end) = self.data.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8(self.data[..end].to_vec()).unwrap();
                let mut lines = head.split("\r\n");
                let first = lines.next().unwrap().to_owned();
                let headers: HashMap<_, _> = lines
                    .map(|l| l.split_once(": ").unwrap())
                    .map(|(n, v)| (n.to_lowercase(), v.to_owned()))
                    .collect();
                let len = headers
                    .get("content-length")
                    .map_or(0, |l| l.parse().unwrap());
                if self.data.len() >= end + 4 + len {
                    let rest = self.data.split_off(end + 4 + len);
                    let message = std::mem::replace(&mut self.data, rest);
                    return Some((first, headers, message[end + 4..].to_vec()));
                }
            }
            let mut chunk = [0; 16 * 1024];
            match self.stream.read(&mut chunk) {
                Ok(0) => return None,
                Ok(n) => self.data.extend(&chunk[..n]),
                Err(e) if e.kind() == ErrorKind::ConnectionReset => return None,
                Err(e) => panic!("no answer: {e}"),
            }
        }
    }

    /// Whether nothing else arrives for a moment.
    fn is_silent(&mut self) -> bool {
        let wait = Duration::from_millis(50);
        self.stream.set_read_timeout(Some(wait)).unwrap();
        let mut chunk = [0; 1];
        let silent = self.data.is_empty() && self.stream.peek(&mut chunk).is_err();
        self.stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        silent
    }

    pub fn reply(&mut self) -> Option<Reply> {
        let (line, headers, body) = self.message()?;
        let status = line.split(' ').nth(1).unwrap().parse().unwrap();
        Some(Reply {
            status,
            headers,
            body,
        })
    }

    pub fn request(&mut self, method: &str, target: &str) -> Reply {
        self.send(method, target, None, Vec::new());
        self.reply().expect("the server closed the connection")
    }

    pub fn post(&mut self, method: &str, target: &str, kind: &str, body: Vec<u8>) -> Reply {
        self.send(method, target, Some(kind), body);
        self.reply().expect("the server closed the connection")
    }

    pub fn plist<const N: usize>(
        &mut self,
        method: &str,
        target: &str,
        items: [(&str, Value); N],
    ) -> Reply {
        self.post(method, target, BINARY, to_binary(dictionary(items)))
    }

    /// Whether the server closes the connection within the time limit.
    /// Like [`Connection::is_closed`], but without waiting more than a moment.
    pub fn is_closed_now(&mut self) -> bool {
        let short = Duration::from_millis(20);
        self.stream.set_read_timeout(Some(short)).unwrap();
        let closed = self.is_closed();
        self.stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        closed
    }

    pub fn is_closed(&mut self) -> bool {
        let mut chunk = [0; 1024];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => return true,
                Ok(_) => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    return false;
                }
                Err(_) => return true,
            }
        }
    }
}

/// A socket of the same family as an address.
fn bind(server: SocketAddr) -> UdpSocket {
    if server.is_ipv6() {
        UdpSocket::bind("[::]:0").unwrap()
    } else {
        UdpSocket::bind("127.0.0.1:0").unwrap()
    }
}

/// The phone's clock, for the server to ask.
struct NtpServer {
    port: u16,
    stop: Arc<AtomicBool>,
    answers: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

impl NtpServer {
    fn start(server: SocketAddr) -> Self {
        let socket = bind(server);
        socket
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let port = socket.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let answers = Arc::new(AtomicU64::new(0));
        let (flag, count) = (Arc::clone(&stop), Arc::clone(&answers));
        let thread = thread::spawn(move || {
            let mut packet = [0; 64];
            while !flag.load(Ordering::Relaxed) {
                let Ok((n, from)) = socket.recv_from(&mut packet) else {
                    continue;
                };
                assert_eq!((n, &packet[..4]), (32, &[0x80, 0xd2, 0, 7][..]));
                let arrived = uptime();
                let answer = ntp::answer(&packet[..n], arrived, uptime()).unwrap();
                let _ = socket.send_to(&answer, from);
                count.fetch_add(1, Ordering::Relaxed);
            }
        });
        Self {
            port,
            stop,
            answers,
            thread: Some(thread),
        }
    }
}

impl Drop for NtpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().unwrap().join();
    }
}

/// How the session is protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pairing {
    /// What an iPhone does when legacy pairing is not advertised.
    None,
    /// `/pair-setup` and `/pair-verify`.
    Legacy,
}

/// A mirroring or music session.
pub struct Phone {
    server: SocketAddr,
    pub control: Connection,
    ntp: Option<NtpServer>,
    pub key: Key,
    pub iv: Key,
}

impl Phone {
    /// Connects and does everything up to the first `SETUP`.
    pub fn connect(server: SocketAddr, pairing: Pairing, mirroring: bool) -> Self {
        let mut control = Connection::rtsp(server);
        assert_eq!(control.request("GET", "/info").status, 200);
        let secret = (pairing == Pairing::Legacy).then(|| pair(&mut control));
        let mut phone = Self::with_control(server, control);
        let reply = phone.setup(secret, mirroring);
        assert_eq!(reply.status, 200);
        phone
    }

    /// Like [`Phone::connect`], when the server has noticed that the previous client is gone.
    pub fn connect_again(server: SocketAddr, mirroring: bool) -> Self {
        let mut tries = 0;
        let control = loop {
            let mut control = Connection::rtsp(server);
            control.send("GET", "/info", None, Vec::new());
            if control.reply().is_some_and(|reply| reply.status == 200) {
                break control;
            }
            tries += 1;
            assert!(tries < 100, "the server is still busy");
            thread::sleep(Duration::from_millis(20));
        };
        let mut phone = Self::with_control(server, control);
        assert_eq!(phone.setup(None, mirroring).status, 200);
        phone
    }

    /// A phone that has not sent `SETUP` yet.
    pub fn with_control(server: SocketAddr, control: Connection) -> Self {
        Self {
            server,
            control,
            ntp: Some(NtpServer::start(server)),
            key: [0; 16],
            iv: [0x44; 16],
        }
    }

    /// The same address with another port. Link-local ones must keep their interface.
    fn at(&self, port: u16) -> SocketAddr {
        let mut address = self.server;
        address.set_port(port);
        address
    }

    /// FairPlay and the first `SETUP`.
    pub fn setup(&mut self, secret: Option<[u8; 32]>, mirroring: bool) -> Reply {
        let octets = "application/octet-stream";
        let mut first = vec![0; 16];
        first[..6].copy_from_slice(b"FPLY\x03\x01");
        first[14] = 1;
        let reply = self.control.post("POST", "/fp-setup", octets, first);
        assert_eq!(reply.body.len(), 142);
        let mut message = [0x31; 164];
        message[..6].copy_from_slice(b"FPLY\x03\x01");
        message[12] = 1;
        let reply = self
            .control
            .post("POST", "/fp-setup", octets, message.to_vec());
        assert_eq!(reply.body[12..], message[144..]);

        // The real phone wraps a key that it chose. Here any wrapped key will do.
        let wrapped = [0x5c; 72];
        self.key = uxplay_playfair::decrypt_key(&message, &wrapped).unwrap();
        if let Some(secret) = secret {
            self.key = pairing::hash_stream_key(&self.key, &secret);
        }
        let port = u64::from(self.ntp.as_ref().unwrap().port);
        self.control.plist(
            "SETUP",
            "rtsp://127.0.0.1/1",
            [
                ("deviceID", "02:00:00:00:00:99".into()),
                ("eiv", Value::Data(self.iv.to_vec())),
                ("ekey", Value::Data(wrapped.to_vec())),
                ("isScreenMirroringSession", mirroring.into()),
                ("model", "iPhone13,2".into()),
                ("name", "Test phone".into()),
                ("timingPort", port.into()),
                ("timingProtocol", "NTP".into()),
            ],
        )
    }

    /// Number of times that the server has asked for the time.
    pub fn clock_requests(&self) -> u64 {
        let ntp = self.ntp.as_ref().unwrap();
        ntp.answers.load(Ordering::Relaxed)
    }

    /// From now on the timing port of the phone does not exist: requests to it fail.
    pub fn stop_clock(&mut self) {
        self.ntp = None;
    }

    /// Second `SETUP`, for one stream. Returns the description of it.
    fn stream(&mut self, stream: Dictionary) -> Dictionary {
        let streams = Value::Array(vec![Value::Dictionary(stream)]);
        let reply = self
            .control
            .plist("SETUP", "rtsp://127.0.0.1/1", [("streams", streams)]);
        assert_eq!(reply.status, 200);
        let streams = reply
            .plist()
            .remove("streams")
            .unwrap()
            .into_array()
            .unwrap();
        streams[0].as_dictionary().unwrap().clone()
    }

    pub fn start_mirror(&mut self) -> Screen {
        static ID: AtomicU64 = AtomicU64::new(u64::MAX / 3);
        let id = ID.fetch_add(1, Ordering::Relaxed);
        let ready = self.stream(dictionary([
            ("type", 110u64.into()),
            ("streamConnectionID", id.into()),
        ]));
        let port = u16::try_from(ready["dataPort"].as_unsigned_integer().unwrap()).unwrap();
        let stream = TcpStream::connect(self.at(port)).unwrap();
        Screen {
            stream,
            encoder: Encoder::new(&self.key, id),
        }
    }

    /// Starts a sound stream of format `ct`.
    pub fn start_audio(&mut self, ct: u64) -> Speaker {
        let control = bind(self.server);
        control.set_read_timeout(Some(TIMEOUT)).unwrap();
        let ready = self.stream(dictionary([
            ("type", 96u64.into()),
            ("ct", ct.into()),
            ("spf", 480u64.into()),
            (
                "controlPort",
                u64::from(control.local_addr().unwrap().port()).into(),
            ),
            ("usingScreen", (ct == 8).into()),
        ]));
        let to = |name: &str| {
            let port = ready[name].as_unsigned_integer().unwrap();
            self.at(u16::try_from(port).unwrap())
        };
        Speaker {
            data: bind(self.server),
            control,
            data_to: to("dataPort"),
            control_to: to("controlPort"),
            key: self.key,
            iv: self.iv,
        }
    }

    pub fn teardown(&mut self, types: &[u64]) {
        let stream = |t: &u64| Value::Dictionary(dictionary([("type", (*t).into())]));
        let items = if types.is_empty() {
            Dictionary::new()
        } else {
            let streams = types.iter().map(stream).collect();
            dictionary([("streams", Value::Array(streams))])
        };
        let body = to_binary(items);
        let reply = self
            .control
            .post("TEARDOWN", "rtsp://127.0.0.1/1", BINARY, body);
        assert_eq!(reply.status, 200);
    }
}

/// `/pair-setup` and `/pair-verify`. Returns the shared secret.
pub fn pair(control: &mut Connection) -> [u8; 32] {
    let octets = "application/octet-stream";
    let mut client = pairing::client::Client::new([0x66; 32]);
    let key = client.public_key().to_vec();
    let reply = control.post("POST", "/pair-setup", octets, key);
    let server_key: [u8; 32] = reply.body.try_into().unwrap();
    let reply = control.post("POST", "/pair-verify", octets, client.first_message());
    let proof = client.second_message(&reply.body, &server_key).unwrap();
    let reply = control.post("POST", "/pair-verify", octets, proof);
    assert_eq!(reply.status, 200);
    client.secret
}

/// What an iPhone does first on each connection for videos: it tries to verify, and as nothing
/// was set up, it starts again from the beginning. RTSP requests, but with a session id and
/// without CSeq.
fn pair_for_video(connection: &mut Connection) {
    connection.pairing = true;
    let first = pairing::client::Client::new([0x66; 32]).first_message();
    let reply = connection.post("POST", "/pair-verify", "application/octet-stream", first);
    assert_eq!((reply.status, reply.body.len()), (200, 0));
    pair(connection);
    connection.pairing = false;
}

/// The mirrored screen.
pub struct Screen {
    stream: TcpStream,
    encoder: Encoder,
}

fn raw_time(remote: u64) -> u64 {
    u64::try_from((u128::from(remote) << 32) / 1_000_000_000).unwrap()
}

impl Screen {
    pub fn parameters(&mut self, sps: &[u8], pps: &[u8], remote: u64) {
        let packet = self.encoder.parameters(sps, pps, 0x16, raw_time(remote));
        self.stream.write_all(&packet).unwrap();
    }

    /// Like [`Screen::parameters`], with a size in pixels.
    pub fn parameters_of(&mut self, sps: &[u8], pps: &[u8], remote: u64, size: (u16, u16)) {
        let mut packet = self.encoder.parameters(sps, pps, 0x16, raw_time(remote));
        for at in [16, 40, 56] {
            packet[at..at + 4].copy_from_slice(&f32::from(size.0).to_le_bytes());
            packet[at + 4..at + 8].copy_from_slice(&f32::from(size.1).to_le_bytes());
        }
        self.stream.write_all(&packet).unwrap();
    }

    pub fn frame(&mut self, units: &[&[u8]], remote: u64) {
        let packet = self.encoder.frame(units, raw_time(remote));
        self.stream.write_all(&packet).unwrap();
    }

    /// Sends without caring whether the server still listens.
    pub fn try_frame(&mut self, units: &[&[u8]], remote: u64) -> bool {
        let packet = self.encoder.frame(units, raw_time(remote));
        self.stream.write_all(&packet).is_ok()
    }

    pub fn raw(&mut self, data: &[u8]) {
        let _ = self.stream.write_all(data);
    }
}

/// A sound stream.
pub struct Speaker {
    data: UdpSocket,
    pub control: UdpSocket,
    data_to: SocketAddr,
    control_to: SocketAddr,
    key: Key,
    iv: Key,
}

impl Speaker {
    pub fn sync(&self, rtp_time: u32, remote: u64) {
        let packet = audio::client::sync(rtp_time, remote);
        self.control.send_to(&packet, self.control_to).unwrap();
    }

    pub fn packet(&self, seq: u16, rtp_time: u32, payload: &[u8]) {
        let packet = audio::client::data(&self.key, &self.iv, seq, rtp_time, payload);
        self.data.send_to(&packet, self.data_to).unwrap();
    }

    pub fn resend(&self, seq: u16, rtp_time: u32, payload: &[u8]) {
        let packet = audio::client::data(&self.key, &self.iv, seq, rtp_time, payload);
        let packet = audio::client::resent(&packet);
        self.control.send_to(&packet, self.control_to).unwrap();
    }

    pub fn raw(&self, data: &[u8]) {
        let _ = self.data.send_to(data, self.data_to);
        let _ = self.control.send_to(data, self.control_to);
    }

    /// Waits for a request to send packets again: the first one and how many.
    pub fn resend_request(&self) -> (u16, u16) {
        let mut packet = [0; 64];
        let (n, _) = self.control.recv_from(&mut packet).unwrap();
        assert_eq!((n, &packet[..2]), (8, &[0x80, 0xd5][..]));
        let word = |at: usize| u16::from_be_bytes([packet[at], packet[at + 1]]);
        (word(4), word(6))
    }
}

/// An app that sends videos, like YouTube.
pub struct VideoApp {
    pub control: Connection,
    reverse: Connection,
    /// Playlists by their location.
    pub playlists: HashMap<String, String>,
}

pub const MASTER: &str = "mlhls://localhost/master.m3u8";

impl VideoApp {
    pub fn connect(server: SocketAddr, session_id: &str) -> Self {
        let mut control = Connection::airplay(server, session_id);
        pair_for_video(&mut control);
        assert_eq!(control.request("GET", "/server-info").status, 200);
        let mut reverse = Connection::airplay(server, session_id)
            .with("X-Apple-Purpose", "event")
            .with("Upgrade", "PTTH/1.0")
            .with("Connection", "Upgrade");
        pair_for_video(&mut reverse);
        let reply = reverse.request("POST", "/reverse");
        assert_eq!(reply.status, 101);
        Self {
            control,
            reverse,
            playlists: HashMap::new(),
        }
    }

    pub fn play(&mut self, uuid: &str, location: &str, start: f64) -> Reply {
        self.control.plist(
            "POST",
            "/play",
            [
                ("uuid", uuid.into()),
                ("Content-Location", location.into()),
                ("Start-Position-Seconds", Value::Real(start)),
                ("clientProcName", "YouTube".into()),
            ],
        )
    }

    /// Whether the server closed the reversed connection.
    pub fn is_reverse_closed(&mut self) -> bool {
        self.reverse.is_closed()
    }

    /// Answers an event, and returns it.
    pub fn event(&mut self) -> Dictionary {
        let (line, _, body) = self.reverse.message().expect("the reversed connection");
        assert_eq!(line, "POST /event HTTP/1.1");
        assert!(self.reverse.is_silent(), "a request before the answer");
        self.reverse
            .raw(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        let body = Value::from_reader_xml(&body[..]).unwrap();
        body.into_dictionary().unwrap()
    }

    /// `playlistInsert`: a video for the list of the receiver.
    pub fn insert(&mut self, uuid: &str, location: &str) -> Reply {
        let item = Value::Dictionary(dictionary([
            ("uuid", uuid.into()),
            ("Content-Location", location.into()),
        ]));
        self.action("playlistInsert", dictionary([("item", item)]))
    }

    /// Answers one request for a playlist. Returns its location.
    pub fn serve_playlist(&mut self) -> String {
        let (line, _, body) = self.reverse.message().expect("the reversed connection");
        assert_eq!(line, "POST /event HTTP/1.1");
        self.reverse
            .raw(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        let body = Value::from_reader_xml(&body[..]).unwrap();
        let request = body.as_dictionary().unwrap()["request"]
            .as_dictionary()
            .unwrap();
        let uri = request["FCUP_Response_URL"].as_string().unwrap().to_owned();
        let id = request["FCUP_Response_RequestID"].clone();
        let mut params = dictionary([
            ("FCUP_Response_URL", uri.as_str().into()),
            ("FCUP_Response_RequestID", id),
        ]);
        match self.playlists.get(&uri) {
            Some(text) => {
                params.insert("FCUP_Response_StatusCode".into(), 0u64.into());
                let data = Value::Data(text.clone().into_bytes());
                params.insert("FCUP_Response_Data".into(), data);
            }
            None => {
                params.insert("FCUP_Response_StatusCode".into(), 404u64.into());
            }
        }
        let reply = self.action("unhandledURLResponse", params);
        assert_eq!(reply.status, 200);
        uri
    }

    /// Answers the requests for playlists until the last one that is needed.
    pub fn serve_playlists(&mut self, count: usize) {
        for _ in 0..count {
            self.serve_playlist();
        }
    }

    pub fn action(&mut self, kind: &str, params: Dictionary) -> Reply {
        let items = [("type", kind.into()), ("params", Value::Dictionary(params))];
        self.control.plist("POST", "/action", items)
    }

    pub fn remove(&mut self, uuid: &str) -> Reply {
        let item = Value::Dictionary(dictionary([("uuid", uuid.into())]));
        self.action("playlistRemove", dictionary([("item", item)]))
    }

    /// `/playback-info`: `None` if there is nothing to say yet.
    pub fn playback_info(&mut self) -> Option<Dictionary> {
        let reply = self.control.request("GET", "/playback-info");
        assert_eq!(reply.status, 200);
        (!reply.body.is_empty()).then(|| {
            let value = Value::from_reader_xml(&reply.body[..]).unwrap();
            value.into_dictionary().unwrap()
        })
    }
}

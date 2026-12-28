//! The media connections of a session: timing (UDP), mirroring (TCP) and audio (UDP). Each one
//! has a thread, which ends when its handle is dropped.

use crate::clock::{SyncClock, now};
use crate::dump::Dump;
use crate::lock;
use crate::player::{AudioFeed, AudioFormat, Frame, Id, Player, Sound, VideoFeed};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::io::{self, ErrorKind, Read};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tracing::{debug, info, warn};
use uxplay_protocol::audio::{self, Receiver};
use uxplay_protocol::crypto::Key;
use uxplay_protocol::mirror::{self, Event};
use uxplay_protocol::ntp;

/// How often a waiting thread checks whether it must end.
const TICK: Duration = Duration::from_millis(50);
const MS: u64 = 1_000_000;

/// A thread that is told to end, and waited for, when this is dropped.
struct Worker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn spawn(name: &str, body: impl FnOnce(&AtomicBool) + Send + 'static) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || body(&flag))?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            warn!("a stream thread panicked");
        }
    }
}

fn stopped(stop: &AtomicBool) -> bool {
    stop.load(Ordering::Relaxed)
}

/// Whether an error only means that nothing arrived in time.
fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
    )
}

/// Asks the client for the time.
pub struct Timing {
    port: u16,
    _worker: Worker,
}

impl Timing {
    pub fn start(local: SocketAddr, client: SocketAddr, clock: Arc<SyncClock>) -> io::Result<Self> {
        let socket = UdpSocket::bind(local)?;
        socket.set_read_timeout(Some(TICK))?;
        let port = socket.local_addr()?.port();
        let worker = Worker::spawn("timing", move |stop| {
            timing_loop(&socket, client, &clock, stop);
        })?;
        Ok(Self {
            port,
            _worker: worker,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

fn timing_loop(socket: &UdpSocket, client: SocketAddr, clock: &SyncClock, stop: &AtomicBool) {
    let mut filter = ntp::Filter::default();
    let mut packet = [0; 128];
    let mut rounds = 0u32;
    while !stopped(stop) {
        let sent = now();
        if let Err(error) = socket.send_to(&filter.request(sent), client) {
            debug!("cannot send a timing request: {error}");
        }
        rounds = rounds.saturating_add(1);
        // Eight quick requests at the start, then one every 3 s.
        let wait = if rounds <= 8 { 250 * MS } else { 3000 * MS };
        while !stopped(stop) && now().saturating_sub(sent) < wait {
            let Ok((len, from)) = socket.recv_from(&mut packet) else {
                continue;
            };
            let arrived = now();
            let answer = packet.get(..len).unwrap_or_default();
            if from.ip() == client.ip()
                && let Some(offset) = filter.response(answer, arrived)
            {
                clock.set_measured(offset);
            }
        }
    }
}

/// Receives a mirrored screen.
pub struct Mirror {
    id: Id,
    port: u16,
    player: Arc<dyn Player>,
    worker: Option<Worker>,
}

/// Called when a stream ends because of an error that the client should notice.
pub type OnFailure = Box<dyn Fn() + Send>;

impl Mirror {
    pub fn start(
        id: Id,
        local: SocketAddr,
        decoder: mirror::Decoder,
        clock: Arc<SyncClock>,
        player: Arc<dyn Player>,
        dump: Arc<Dump>,
        on_failure: OnFailure,
    ) -> io::Result<Self> {
        let listener = listen(local)?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let mut receiver = MirrorReceiver {
            id,
            decoder,
            clock,
            player: Arc::clone(&player),
            dump,
            feed: None,
            format: None,
        };
        let worker = Worker::spawn("mirror", move |stop| match receiver.run(&listener, stop) {
            Ok(()) => debug!("mirroring stream ended"),
            Err(error) => {
                warn!("mirroring stream failed: {error}");
                on_failure();
            }
        })?;
        Ok(Self {
            id,
            port,
            player,
            worker: Some(worker),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        // The player first: the thread may be waiting for it.
        self.player.close_stream(self.id);
        self.worker = None;
        // The thread may have opened its feed in between.
        self.player.close_stream(self.id);
    }
}

/// A listener on a port that a previous stream may have used just before.
pub fn listen(local: SocketAddr) -> io::Result<TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(
        Domain::for_address(local),
        Type::STREAM,
        Some(Protocol::TCP),
    )?;
    socket.set_reuse_address(true)?;
    if local.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    socket.bind(&local.into())?;
    socket.listen(16)?;
    Ok(socket.into())
}

struct MirrorReceiver {
    id: Id,
    decoder: mirror::Decoder,
    clock: Arc<SyncClock>,
    player: Arc<dyn Player>,
    dump: Arc<Dump>,
    feed: Option<Box<dyn VideoFeed>>,
    format: Option<(mirror::Codec, mirror::Geometry)>,
}

impl MirrorReceiver {
    fn run(&mut self, listener: &TcpListener, stop: &AtomicBool) -> io::Result<()> {
        let mut stream = loop {
            if stopped(stop) {
                return Ok(());
            }
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if is_timeout(&error) => thread::sleep(Duration::from_millis(10)),
                Err(error) => return Err(error),
            }
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(TICK))?;
        let keepalive = socket2::TcpKeepalive::new()
            .with_time(Duration::from_secs(10))
            .with_interval(Duration::from_secs(10))
            .with_retries(6);
        socket2::SockRef::from(&stream).set_tcp_keepalive(&keepalive)?;

        let mut header = [0; mirror::HEADER_LEN];
        while read_exact(&mut stream, &mut header, stop)? {
            let parsed = mirror::Header::parse(header).map_err(io::Error::other)?;
            // The memory grows as the data arrive: the header alone cannot claim 32 MiB.
            let Some(payload) = read_payload(&mut stream, parsed.payload_len(), stop)? else {
                break;
            };
            let output = self.decoder.packet(&parsed, payload);
            let output = output.map_err(io::Error::other)?;
            if let Some(reason) = output.dropped {
                debug!("dropped: {reason}");
            }
            for event in output.events {
                self.event(event);
            }
        }
        Ok(())
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Format { codec, geometry } => {
                let changed = self.format != Some((codec, geometry));
                if changed {
                    info!("mirroring {codec:?} {geometry:?}");
                }
                self.format = Some((codec, geometry));
                match &mut self.feed {
                    Some(feed) if changed => feed.resize(geometry),
                    Some(_) => {}
                    None => self.feed = self.player.open_video(self.id, codec, geometry),
                }
            }
            Event::Statistics(data) => self.dump.statistics(&data),
            Event::Paused(paused) => self.player.pause_stream(self.id, paused),
            Event::Frame {
                data,
                timestamp,
                key,
            } => {
                if let Some((codec, _)) = self.format {
                    self.dump.video(&data, codec);
                }
                let remote = ntp::remote_time_from_video(timestamp);
                let time = self.clock.local(remote, now());
                let mut frame = Frame { data, time, key };
                // A video may have taken the screen, and may have ended by now.
                if self.feed.is_none()
                    && key
                    && let Some((codec, geometry)) = self.format
                {
                    self.feed = self.player.open_video(self.id, codec, geometry);
                    // The client sent them long ago. It does no harm if it repeats them now.
                    let known = self.decoder.known_parameters();
                    frame.data.splice(..0, known.iter().copied());
                }
                if let Some(feed) = &mut self.feed
                    && feed.push(frame).is_err()
                {
                    // The next key frame opens it again.
                    info!("the picture is no longer shown");
                    self.feed = None;
                }
            }
        }
    }
}

/// Fills `buffer`. Returns `false` if the client closed the connection or the thread must end.
fn read_exact(stream: &mut TcpStream, buffer: &mut [u8], stop: &AtomicBool) -> io::Result<bool> {
    let mut rest = buffer;
    while !rest.is_empty() {
        if stopped(stop) {
            return Ok(false);
        }
        match stream.read(rest) {
            Ok(0) => return Ok(false),
            Ok(n) => rest = rest.get_mut(n..).unwrap_or_default(),
            Err(error) if is_timeout(&error) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

fn read_payload(
    stream: &mut TcpStream,
    len: usize,
    stop: &AtomicBool,
) -> io::Result<Option<Vec<u8>>> {
    const STEP: usize = 1024 * 1024;
    let mut payload = Vec::new();
    while payload.len() < len {
        let start = payload.len();
        payload.resize(len.min(start + STEP), 0);
        let part = payload.get_mut(start..).unwrap_or_default();
        if !read_exact(stream, part, stop)? {
            return Ok(None);
        }
    }
    Ok(Some(payload))
}

/// Receives sound.
pub struct Audio {
    id: Id,
    data_port: u16,
    control_port: u16,
    player: Arc<dyn Player>,
    flush: Arc<Flush>,
    worker: Option<Worker>,
}

/// What the client said about its audio stream, and where to receive it.
pub struct AudioSetup {
    pub data: SocketAddr,
    pub control: SocketAddr,
    /// Where to ask for lost packets. The port is 0 if the client cannot send them again.
    pub client: SocketAddr,
    pub format: AudioFormat,
    pub key: Key,
    pub iv: Key,
}

impl Audio {
    pub fn start(
        id: Id,
        setup: &AudioSetup,
        clock: Arc<SyncClock>,
        player: Arc<dyn Player>,
        dump: Arc<Dump>,
    ) -> io::Result<Self> {
        let data = UdpSocket::bind(setup.data)?;
        let control = UdpSocket::bind(setup.control)?;
        // Packets wait here while a pipeline is made. The kernel may give less.
        let _ = socket2::SockRef::from(&data).set_recv_buffer_size(1 << 20);
        data.set_nonblocking(true)?;
        control.set_nonblocking(true)?;
        let flush = Arc::new(Flush::default());
        let can_resend = setup.client.port() != 0;
        let mut receiver = AudioReceiver {
            id,
            format: setup.format,
            packets: Receiver::new(setup.format.codec, setup.key, setup.iv, can_resend),
            client: setup.client,
            clock,
            player: Arc::clone(&player),
            dump,
            feed: None,
            requests: 0,
            retry_at: 0,
            retry_after: 500 * MS,
            flush: Arc::clone(&flush),
            report: Report::new(now()),
        };
        let data_port = data.local_addr()?.port();
        let control_port = control.local_addr()?.port();
        let worker = Worker::spawn("audio", move |stop| {
            if let Err(error) = receiver.run(&data, &control, stop) {
                warn!("audio stream failed: {error}");
            }
        })?;
        Ok(Self {
            id,
            data_port,
            control_port,
            player,
            flush,
            worker: Some(worker),
        })
    }

    pub fn data_port(&self) -> u16 {
        self.data_port
    }

    pub fn control_port(&self) -> u16 {
        self.control_port
    }

    /// Discards the sound that has not been played yet. What comes next begins with the packet
    /// `next`, if the client says it: older ones may still be on their way.
    pub fn flush(&self, next: Option<u16>) {
        *lock(&self.flush) = Some(next);
        self.player.flush_audio(self.id);
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.player.close_stream(self.id);
        self.worker = None;
        self.player.close_stream(self.id);
    }
}

/// The client wants to discard the sound before a packet, or all of it.
type Flush = Mutex<Option<Option<u16>>>;

struct AudioReceiver {
    id: Id,
    format: AudioFormat,
    packets: Receiver,
    client: SocketAddr,
    clock: Arc<SyncClock>,
    player: Arc<dyn Player>,
    dump: Arc<Dump>,
    feed: Option<Box<dyn AudioFeed>>,
    requests: u16,
    /// When to ask the player again, after it refused or ended the stream.
    retry_at: u64,
    /// Doubled each time, because a sound card that fails once usually fails again.
    retry_after: u64,
    flush: Arc<Flush>,
    report: Report,
}

/// What is told about the network every 10 seconds (`-d`).
struct Report {
    since: u64,
    last_arrival: Option<u64>,
    /// Longest time without packets.
    silence: u64,
    /// Shortest and longest time between the moment of a packet and its arrival.
    delay: Option<(i64, i64)>,
}

impl Report {
    const INTERVAL: u64 = 10_000 * MS;

    fn new(since: u64) -> Self {
        Self {
            since,
            last_arrival: None,
            silence: 0,
            delay: None,
        }
    }

    fn arrival(&mut self, now: u64, time: Option<u64>) {
        if let Some(last) = self.last_arrival.replace(now) {
            self.silence = self.silence.max(now.saturating_sub(last));
        }
        if let Some(time) = time {
            let delay = now.cast_signed().saturating_sub(time.cast_signed());
            let (least, most) = self.delay.unwrap_or((delay, delay));
            self.delay = Some((least.min(delay), most.max(delay)));
        }
    }
}

impl AudioReceiver {
    fn run(&mut self, data: &UdpSocket, control: &UdpSocket, stop: &AtomicBool) -> io::Result<()> {
        /// Time between the capture of AAC-ELD sound and its arrival, until the client says it.
        const DELAY: u64 = 200 * MS;
        let mut buffer = [0; 8192];
        while !stopped(stop) {
            let mut sockets = [
                PollFd::new(data, PollFlags::IN),
                PollFd::new(control, PollFlags::IN),
            ];
            let timeout = Timespec {
                tv_sec: 0,
                tv_nsec: 20_000_000,
            };
            match poll(&mut sockets, Some(&timeout)) {
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
            let flush = lock(&self.flush).take();
            if let Some(next) = flush {
                self.packets.flush(next);
            }
            if now().saturating_sub(self.report.since) >= Report::INTERVAL {
                self.tell();
            }
            if let Some(margin) = self.feed.as_ref().and_then(|feed| feed.margin()) {
                // Until the moment of the packet, except what the decoder needs.
                self.packets.set_patience(margin.saturating_sub(60 * MS));
            }
            // Each socket is read until it is empty, but not forever.
            for _ in 0..64 {
                let Ok(len) = control.recv(&mut buffer) else {
                    break;
                };
                self.packets.control(buffer.get(..len).unwrap_or_default());
            }
            for _ in 0..64 {
                let Ok(len) = data.recv(&mut buffer) else {
                    break;
                };
                let packet = buffer.get(..len).unwrap_or_default();
                if self.format.codec == audio::Codec::AacEld
                    && !self.packets.is_synced()
                    && let Some(remote) = self.clock.remote(now())
                {
                    self.packets
                        .assume_sync(packet, remote.saturating_add(DELAY));
                }
                self.packets.data(packet);
                let arrival = now();
                let remote = audio::rtp_time(packet).and_then(|t| self.packets.remote_time(t));
                let time = remote.map(|remote| self.clock.local(remote, arrival));
                self.report.arrival(arrival, time);
            }
            if let (Some(needed), Some(feed)) = (self.packets.take_needed(), &mut self.feed) {
                feed.resend_needed(needed);
            }
            while let Some(packet) = self.packets.next(now()) {
                self.play(packet);
            }
            if let Some((first, count)) = self.packets.missing(now()) {
                self.requests = self.requests.wrapping_add(1);
                let request = audio::resend_request(self.requests, first, count);
                if let Err(error) = control.send_to(&request, self.client) {
                    debug!("cannot ask for lost packets: {error}");
                }
            }
        }
        self.tell();
        Ok(())
    }

    fn tell(&mut self) {
        let report = std::mem::replace(&mut self.report, Report::new(now()));
        self.report.last_arrival = report.last_arrival;
        let counters = self.packets.take_counters();
        let margin = self.feed.as_ref().and_then(|feed| feed.margin());
        let playout = self.feed.as_mut().and_then(|feed| feed.playout());
        if counters.packets == 0 {
            return;
        }
        let playout = match (margin, playout) {
            (Some(margin), Some(p)) => format!(
                "; heard {} ms after it arrives, {} breaks, {} too late",
                margin / MS,
                p.breaks,
                p.dropped
            ),
            _ => String::new(),
        };
        let (least, most) = report.delay.unwrap_or_default();
        debug!(
            "sound {:?} in {:.1} s: {} packets, {} missing, {} sent again in time, {} given up; \
             longest silence {} ms; delay from {} to {} ms{playout}",
            self.format.codec,
            now().saturating_sub(report.since) as f64 / 1e9,
            counters.packets,
            counters.missing,
            counters.resent,
            counters.given_up,
            report.silence / MS,
            least / MS.cast_signed(),
            most / MS.cast_signed(),
        );
    }

    fn play(&mut self, packet: audio::Packet) {
        self.dump.audio(&packet.data, self.format.codec);
        if self.feed.is_none() && now() >= self.retry_at {
            self.feed = self.player.open_audio(self.id, self.format);
            self.retry_at = now().saturating_add(self.retry_after);
            self.retry_after = (self.retry_after * 2).min(5000 * MS);
        }
        let sound = Sound {
            time: self.clock.local(packet.remote_time, now()),
            data: packet.data,
            rtp_time: packet.rtp_time,
            discontinuity: packet.discontinuity,
        };
        if let Some(feed) = &mut self.feed
            && feed.push(sound).is_err()
        {
            info!("the sound is no longer played");
            self.feed = None;
        }
    }
}

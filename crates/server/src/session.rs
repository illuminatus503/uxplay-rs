//! The state of the receiver: who is connected and what is being received.
//!
//! All requests of all connections go through [`Session::handle`], one at a time, so there are
//! no races between them. It never waits for the player.

use crate::clock::SyncClock;
use crate::dump::Dump;
use crate::journal;
use crate::player::{AudioFormat, Client, Host, Id, Player, VideoState};
use crate::streams::{Audio, AudioSetup, Mirror, Timing};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use plist::Value;
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};
use uxplay_protocol::crypto::{self, Key};
use uxplay_protocol::fairplay::{Error as FairPlayError, FairPlay};
use uxplay_protocol::fcup::{self, Action, Play, Playback};
use uxplay_protocol::hls::{CodecLimits, Languages, Next, Playlists};
use uxplay_protocol::http::{Protocol, Request, Response};
use uxplay_protocol::info::{self, BINARY_TYPE, Display, Record, XML_TYPE};
use uxplay_protocol::pairing::{self, Identity};
use uxplay_protocol::plists::{self, dictionary, parse_dictionary};
use uxplay_protocol::service::Receiver;
use uxplay_protocol::{SOURCE_VERSION, audio, digest, dmap, mirror};

/// After a video that the client ended, an iPhone often stays connected and opens a stream of
/// sound, so that everything it does is heard here. If no other video, and no mirroring, has
/// begun after this time, its connection is closed.
const LEFTOVER_TIMEOUT: Duration = Duration::from_secs(4);
/// The same after a video that played to its end: the client may show what comes next for some
/// seconds before it begins.
const NEXT_VIDEO_TIMEOUT: Duration = Duration::from_secs(15);
/// Time to wait for the answer to a request on the reversed connection before the next one.
const EVENT_TIMEOUT: Duration = Duration::from_secs(3);
/// How many times a playlist is asked for again if the client could not get it.
const PLAYLIST_RETRIES: u32 = 3;
/// To move a video that plays, an iPhone pauses it, asks for the position, and pauses it again.
/// It waits until it is told that the video plays. These are the longest times between the first
/// two (0.2 to 0.6 s were seen), and between the last two.
const PAUSE_BEFORE_SEEK: Duration = Duration::from_secs(1);
const PAUSE_AFTER_SEEK: Duration = Duration::from_millis(800);
/// How often the client is told again whether the video plays or is paused. Its button follows
/// these events, and it can change by itself, for example while the user looks for a position.
const TELL_AGAIN: Duration = Duration::from_secs(2);
/// Connections that clients may have open, as in an Apple TV.
const MAX_CLIENT_CONNECTIONS: usize = 12;
/// Connections that our own player may have open.
const MAX_LOCAL_CONNECTIONS: usize = 32;
/// Time in which a connection must say what it is for.
const IDENTIFY_TIMEOUT: Duration = Duration::from_secs(60);
/// While a video plays, the client may say nothing for much longer than while mirroring.
const VIDEO_TIMEOUT: Duration = Duration::from_secs(75);
/// Time for which a video goes on after the client closed all its connections.
const ORPHAN_TIMEOUT: Duration = Duration::from_millis(1500);
/// After this silence, a new connection of the same client replaces its old one.
const STALE: Duration = Duration::from_secs(5);
/// Videos whose playlists are kept, to continue them after an advertisement.
const MAX_VIDEOS: usize = 10;
/// Shorter videos are taken for advertisements, and not kept.
const MIN_KEPT_DURATION: f64 = 90.0;
const MAX_PASSWORD_ATTEMPTS: u32 = 3;

/// Who may connect.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Auth {
    #[default]
    Open,
    /// The client types a PIN once; `None` means a random one.
    Pin(Option<String>),
    /// The client types a password each time; `None` means a random one.
    Password(Option<String>),
}

/// Local ports for the streams; 0 means any.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamPorts {
    pub mirror: u16,
    pub timing: u16,
    pub audio_control: u16,
    pub audio_data: u16,
}

#[derive(Clone)]
pub struct Config {
    pub receiver: Receiver,
    pub identity: Identity,
    pub display: Display,
    /// Whether to accept videos ("AirPlay streaming"), and not only the mirrored screen.
    pub hls: bool,
    pub limits: Option<CodecLimits>,
    pub languages: Languages,
    pub auth: Auth,
    /// Whether a new client may replace the one that is connected.
    pub allow_takeover: bool,
    /// Latency that is announced for music.
    pub audio_latency: Duration,
    pub ports: StreamPorts,
    /// Silence after which a client is considered lost. `None`: never.
    pub timeout: Option<Duration>,
    /// Initial volume, in the client's units.
    pub volume: f64,
    pub dump: Arc<Dump>,
}

/// The way back to a client.
pub trait Link: Send + Sync {
    fn send(&self, data: &[u8]) -> io::Result<()>;
    /// Makes the thread that reads from this connection end.
    fn close(&self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConnId(u64);

impl std::fmt::Display for ConnId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// What a connection turned out to be for. It is known from its first request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    New,
    /// Mirroring and music.
    Raop,
    /// Control of a video.
    AirPlay,
    /// Reversed: we send requests on it.
    Event,
    /// Our own player, downloading playlists.
    Local,
}

struct Peer {
    kind: Kind,
    link: Arc<dyn Link>,
    local: SocketAddr,
    remote: SocketAddr,
    since: Instant,
    last_seen: Instant,
    pairing: pairing::Session,
    pair_verified: bool,
    authenticated: bool,
    /// Whether the client declared this a screen mirroring session.
    mirroring: bool,
    fairplay: FairPlay,
    session_id: Option<String>,
    streams: Option<Streams>,
}

/// What a `SETUP` created. Dropping it ends everything.
struct Streams {
    key: Key,
    iv: Key,
    clock: Arc<SyncClock>,
    mirror: Option<Mirror>,
    audio: Option<Audio>,
    /// What the client said about its music before the sound.
    early: Vec<About>,
    _timing: Option<Timing>,
}

/// Something that is told about the music.
enum About {
    /// Start, position and end, in RTP time.
    Progress(u32, u32, u32),
    Artwork(Vec<u8>),
    Track(dmap::Track),
}

struct Video {
    /// Id of the playback. It changes when the video is played again.
    id: Id,
    uuid: String,
    location: String,
    session_id: String,
    /// Of the client.
    address: IpAddr,
    /// `None` if the player gets the video directly from its origin.
    playlists: Option<Playlists>,
    /// Where it begins. The client may change this until the player has the video.
    start: f64,
    /// Whether the client paused it before the player had it.
    paused: bool,
    /// Where it was when it was interrupted.
    resume: Option<f64>,
    requests: u64,
    /// Whether the player has it.
    started: bool,
    failed: bool,
    /// Its duration, once it has played to its end.
    finished: Option<f64>,
    /// How many times a playlist was asked for again.
    retries: u32,
    /// Number of this video in the events for the client.
    number: u64,
    /// When the client paused it, until it plays again.
    paused_at: Option<Instant>,
    /// When it was moved while it played.
    moved_at: Option<Instant>,
    /// Last state that the client was told.
    told: Option<(&'static str, Instant)>,
}

#[derive(Default)]
struct RandomPassword {
    password: String,
    device_id: String,
    attempts: u32,
}

pub struct Session {
    config: Config,
    port: u16,
    player: Arc<dyn Player>,
    host: Arc<dyn Host>,
    peers: BTreeMap<ConnId, Peer>,
    next_id: u64,
    videos: Vec<Video>,
    /// `uuid` of the video that is shown or being prepared.
    current: Option<String>,
    volume: f64,
    pin: Option<String>,
    nonce: Option<String>,
    random_password: Option<RandomPassword>,
    remote_control: bool,
    last_client: Instant,
    /// When a client ended its video, and its address, until another video begins.
    ended: Option<(Instant, IpAddr)>,
    /// Since when the session of the current video has no connections.
    abandoned: Option<Instant>,
    /// Video that the client wants after the current one, with its session and address.
    queued: Option<(Play, String, IpAddr)>,
    /// Requests for the client. Each one waits for the answer to the one before.
    events: VecDeque<Vec<u8>>,
    event_sent: Option<Instant>,
    /// Number of videos so far.
    plays: u64,
    /// Number of connections that the player knows.
    reported: usize,
}

fn status(code: u16, reason: &'static str) -> Response {
    Response::new(code, reason)
}

/// Clients go on if a request that we do not know seems to work, so UxPlay does the same.
fn unknown(request: &Request) -> Response {
    let target = journal::target(request);
    info!("unknown request: {} {target}", request.method);
    Response::ok()
}

fn binary(dict: plist::Dictionary) -> Response {
    Response::ok().body(BINARY_TYPE, plists::to_binary(dict))
}

/// Value of `name` in the query of a URL.
fn query(target: &str, name: &str) -> Option<f64> {
    let (_, query) = target.split_once('?')?;
    let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    let (_, value) = pairs.find(|(key, _)| *key == name)?;
    value.parse().ok().filter(|v: &f64| v.is_finite())
}

impl Session {
    /// `port` is where this same server listens.
    pub fn new(config: Config, port: u16, player: Arc<dyn Player>, host: Arc<dyn Host>) -> Self {
        Self {
            volume: config.volume,
            config,
            port,
            player,
            host,
            peers: BTreeMap::new(),
            next_id: 0,
            videos: Vec::new(),
            current: None,
            pin: None,
            nonce: None,
            random_password: None,
            remote_control: false,
            last_client: Instant::now(),
            ended: None,
            abandoned: None,
            queued: None,
            events: VecDeque::new(),
            event_sent: None,
            plays: 0,
            reported: 0,
        }
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Registers a connection. `None` if there are too many.
    pub fn connect(
        &mut self,
        link: Arc<dyn Link>,
        local: SocketAddr,
        remote: SocketAddr,
    ) -> Option<ConnId> {
        let open = self
            .peers
            .values()
            .filter(|p| p.kind != Kind::Local)
            .count();
        if open >= MAX_CLIENT_CONNECTIONS || self.peers.len() >= MAX_LOCAL_CONNECTIONS {
            warn!("too many connections: one is refused");
            return None;
        }
        let id = ConnId(self.new_id());
        let now = Instant::now();
        let peer = Peer {
            kind: Kind::New,
            link,
            local,
            remote,
            since: now,
            last_seen: now,
            pairing: pairing::Session::new(self.config.identity.clone()),
            pair_verified: false,
            authenticated: false,
            mirroring: false,
            fairplay: FairPlay::default(),
            session_id: None,
            streams: None,
        };
        self.peers.insert(id, peer);
        self.report_clients();
        Some(id)
    }

    /// Forgets a connection that was closed, and ends its streams.
    pub fn disconnect(&mut self, id: ConnId) {
        let Some(peer) = self.peers.remove(&id) else {
            return;
        };
        debug!("{id} closed ({:?})", peer.kind);
        if peer.kind != Kind::Local && peer.kind != Kind::New {
            self.last_client = Instant::now();
        }
        // First its streams end.
        drop(peer);
        self.report_clients();
        if !self.has_clients() && std::mem::take(&mut self.remote_control) {
            self.host.remote_control(None);
        }
    }

    fn report_clients(&mut self) {
        let peers = self.peers.values();
        let count = peers.filter(|p| p.kind != Kind::Local).count();
        if count != self.reported {
            self.reported = count;
            self.player.set_clients(count);
        }
    }

    pub fn kind(&self, id: ConnId) -> Option<Kind> {
        self.peers.get(&id).map(|peer| peer.kind)
    }

    fn has_clients(&self) -> bool {
        let client = |p: &Peer| !matches!(p.kind, Kind::Local | Kind::New);
        self.peers.values().any(client)
    }

    /// Ends what has been silent for too long. To be called some times per second.
    pub fn tick(&mut self, now: Instant) {
        self.check_end();
        self.tell_state();
        if self
            .event_sent
            .is_some_and(|sent| now.saturating_duration_since(sent) > EVENT_TIMEOUT)
        {
            debug!("no answer on the event channel: the next request is sent");
            self.event_sent = None;
            self.send_events();
        }
        self.close_leftover(now);
        for peer in self.peers.values() {
            if peer.kind == Kind::New && now.duration_since(peer.since) > IDENTIFY_TIMEOUT {
                peer.link.close();
            }
        }
        let silence = now.saturating_duration_since(self.last_client);
        if !self.has_clients() {
            if self.current.is_some() && silence > ORPHAN_TIMEOUT {
                info!("the client left: the video ends");
                self.forget_videos();
            }
            return;
        }
        let limit = self.config.timeout.map(|limit| {
            if self.current.is_some() {
                limit.max(VIDEO_TIMEOUT)
            } else {
                limit
            }
        });
        if limit.is_some_and(|limit| silence > limit) {
            warn!(
                "nothing from the client for {} s: closing",
                silence.as_secs()
            );
            self.close_clients(None);
        }
    }

    /// See [`LEFTOVER_TIMEOUT`].
    fn close_leftover(&mut self, now: Instant) {
        // An app that is closed may leave its video without stopping it.
        if let Some(video) = self.current_video() {
            let mut sessions = self.peers.values().filter_map(|p| p.session_id.as_ref());
            if sessions.any(|session| *session == video.session_id) {
                self.abandoned = None;
            } else {
                let since = self.abandoned.unwrap_or(now);
                let address = video.address;
                self.abandoned = Some(since);
                if now.saturating_duration_since(since) >= LEFTOVER_TIMEOUT {
                    info!("the client left its video: it ends");
                    self.forget_videos();
                    self.ended = Some((since, address));
                }
            }
        } else {
            self.abandoned = None;
        }
        let Some((_, address)) = self
            .ended
            .filter(|(at, _)| now.saturating_duration_since(*at) >= LEFTOVER_TIMEOUT)
        else {
            return;
        };
        self.ended = None;
        if self.current_video().is_some_and(|v| v.finished.is_some()) {
            self.forget_videos();
        }
        for (id, peer) in &mut self.peers {
            let mirrors =
                peer.mirroring || peer.streams.as_ref().is_some_and(|s| s.mirror.is_some());
            if peer.kind != Kind::Raop || mirrors {
                continue;
            }
            if peer.remote.ip() == address {
                info!("{id} closed: its client ended the video, and nothing else has begun");
                peer.streams = None;
                peer.link.close();
            } else {
                debug!("{id} stays: it is from another address than the video that ended");
            }
        }
    }

    /// Closes the connections of clients, except one, and ends everything that they started.
    fn close_clients(&mut self, except: Option<ConnId>) {
        for (id, peer) in &mut self.peers {
            if Some(*id) != except && peer.kind != Kind::Local {
                peer.streams = None;
                peer.link.close();
            }
        }
        self.ended = None;
        self.forget_videos();
    }

    /// Ends everything, when the user closes the window or the program ends.
    pub fn close_all(&mut self) {
        self.close_clients(None);
    }

    /// Answers a request. `None` means that it must be ignored.
    pub fn handle(&mut self, id: ConnId, request: &Request) -> Option<Response> {
        let cseq = request.header("CSeq");
        // A client that found us through a Bluetooth beacon asks for our records without CSeq.
        let beacon = request.protocol == Protocol::Rtsp
            && cseq.is_none()
            && (request.target.contains("txtAirPlay") || request.target.contains("txtRAOP"));
        let rtsp = cseq.is_some() || beacon;
        let peer = self.peers.get_mut(&id)?;
        peer.last_seen = Instant::now();
        if !rtsp && !self.config.hls {
            return None;
        }
        let details = match request.method.as_str() {
            "SETUP" | "TEARDOWN" if tracing::enabled!(tracing::Level::DEBUG) => {
                journal::streams(request)
            }
            _ => String::new(),
        };
        let response = if request.headers_too_large() {
            status(431, "Request Header Fields Too Large").disconnect()
        } else {
            match self.identify(id, request, rtsp) {
                Err(response) => response,
                Ok(kind) => {
                    if kind != Kind::Local {
                        self.last_client = Instant::now();
                        self.export_remote_control(request);
                    }
                    match kind {
                        Kind::Local => return Some(self.local(request)),
                        // An iPhone also sends RTSP requests, without CSeq, on its connections
                        // for videos: it pairs each one.
                        Kind::Raop => self.rtsp(id, request),
                        _ if request.protocol == Protocol::Rtsp => self.rtsp(id, request),
                        _ => self.airplay(id, request),
                    }
                }
            }
        };
        debug!(
            "{id} session {} {:?} {} {}{details} -> {}",
            journal::session(request.header("X-Apple-Session-ID")),
            request.protocol,
            request.method,
            journal::target(request),
            response.status
        );
        let mut response = response.header("Server", &format!("AirTunes/{SOURCE_VERSION}"));
        if let Some(cseq) = cseq {
            response = response.header("CSeq", cseq);
            if request.method != "RECORD" && response.status == 200 {
                response = response.header("Audio-Jack-Status", "connected; type=digital");
            }
        }
        Some(response)
    }

    /// Finds out what a connection is for, and whether it is allowed.
    fn identify(&mut self, id: ConnId, request: &Request, rtsp: bool) -> Result<Kind, Response> {
        let session_id = request.header("X-Apple-Session-ID");
        let peer = self.peers.get_mut(&id).ok_or_else(Response::bad_request)?;
        if session_id.is_some() && rtsp {
            return Err(Response::bad_request().disconnect());
        }
        if let (Some(old), Some(new)) = (peer.session_id.as_deref(), session_id)
            && old != new
        {
            return Err(Response::bad_request().disconnect());
        }
        if peer.session_id.is_none() {
            peer.session_id = session_id.map(str::to_owned);
        }
        if peer.kind != Kind::New {
            // One connection is for one thing.
            return if (peer.kind == Kind::Raop) == rtsp {
                Ok(peer.kind)
            } else {
                Err(Response::bad_request().disconnect())
            };
        }
        let remote = peer.remote;
        let kind = if rtsp {
            Kind::Raop
        } else if session_id.is_some() {
            Kind::AirPlay
        } else if remote.ip().to_canonical().is_loopback() {
            Kind::Local
        } else {
            return Err(Response::bad_request().disconnect());
        };
        if kind == Kind::Raop {
            self.make_room(id, remote)?;
        }
        if let Some(peer) = self.peers.get_mut(&id) {
            peer.kind = kind;
        }
        if kind == Kind::Local {
            // It had been counted as a client.
            self.report_clients();
        } else {
            let same = |p: &&Peer| p.kind != Kind::Local && p.remote.ip() == remote.ip();
            let others = self.peers.values().filter(same).count().saturating_sub(1);
            info!("{id} is a new {kind:?} connection; its client has {others} others");
        }
        Ok(kind)
    }

    /// Only one client can mirror or play music.
    fn make_room(&mut self, id: ConnId, remote: SocketAddr) -> Result<(), Response> {
        let other = |(other, peer): (&ConnId, &Peer)| {
            (*other != id && peer.kind == Kind::Raop).then_some(*other)
        };
        let Some(old) = self.peers.iter().find_map(other) else {
            return Ok(());
        };
        if self.config.allow_takeover {
            info!("{id} replaces the client that was connected");
            self.close_clients(Some(id));
            self.peers
                .retain(|other, p| *other == id || p.kind == Kind::Local);
            return Ok(());
        }
        let stale = self.peers.get(&old).is_some_and(|peer| {
            peer.remote.ip() == remote.ip() && peer.last_seen.elapsed() > STALE
        });
        if stale {
            info!("the client of {old} connected again as {id}");
            if let Some(peer) = self.peers.remove(&old) {
                peer.link.close();
            }
            return Ok(());
        }
        info!("{id} refused: another client is connected");
        let reason = "Conflict: Server is connected to another client";
        Err(status(409, reason).disconnect())
    }

    fn export_remote_control(&mut self, request: &Request) {
        if self.remote_control {
            return;
        }
        if let Some(remote) = request.header("Active-Remote") {
            let dacp = request.header("DACP-ID").unwrap_or_default();
            self.host.remote_control(Some((dacp, remote)));
            self.remote_control = true;
        }
    }

    // ---- Mirroring and music ----

    fn rtsp(&mut self, id: ConnId, request: &Request) -> Response {
        const PUBLIC: &str =
            "SETUP, RECORD, FLUSH, TEARDOWN, OPTIONS, GET_PARAMETER, SET_PARAMETER";
        let target = request.target.as_str();
        match request.method.as_str() {
            "GET" if target.contains("/info") => self.info(id, request),
            "POST" => match target {
                "/feedback" => Response::ok(),
                "/audioMode" => Response::ok(),
                "/fp-setup" => self.fairplay(id, request),
                "/pair-setup" => self.pair_setup(id, request),
                "/pair-verify" => self.pair_verify(id, request),
                "/pair-pin-start" => self.pin_start(),
                "/pair-setup-pin" => self.pin_setup(id, request),
                _ => unknown(request),
            },
            "OPTIONS" => Response::ok().header("Public", PUBLIC),
            "SETUP" => self.setup(id, request),
            "RECORD" => {
                let latency = self.config.audio_latency.as_secs_f64() * audio::SAMPLE_RATE;
                Response::ok()
                    .header("Audio-Latency", &(latency as u64).to_string())
                    .header("Audio-Jack-Status", "connected; type=analog")
            }
            "FLUSH" => {
                let streams = self.peers.get(&id).and_then(|p| p.streams.as_ref());
                // "seq=1234;rtptime=5678"
                let next = request.header("RTP-Info").and_then(|info| {
                    let sequence = info.strip_prefix("seq=")?.split(';').next()?;
                    sequence.trim().parse().ok()
                });
                if let Some(audio) = streams.and_then(|s| s.audio.as_ref()) {
                    audio.flush(next);
                }
                Response::ok()
            }
            "TEARDOWN" => self.teardown(id, request),
            "GET_PARAMETER" => self.get_parameter(request),
            "SET_PARAMETER" => self.set_parameter(id, request),
            "GET" => unknown(request),
            _ => status(501, "Not Implemented"),
        }
    }

    fn info(&self, id: ConnId, request: &Request) -> Response {
        if request.has_binary_plist() && !request.body.is_empty() {
            // The client wants one of our records.
            let dict = parse_dictionary(&request.body).unwrap_or_default();
            let wanted = dict
                .get("qualifier")
                .and_then(|q| q.as_array()?.first()?.as_string());
            return match wanted {
                Some("txtAirPlay") => self.record(Record::AirPlay),
                Some("txtRAOP") => self.record(Record::Raop),
                _ => binary(plist::Dictionary::new()),
            };
        }
        if request.header("CSeq").is_none() {
            // "/info?txtAirPlay?txtRAOP", after a Bluetooth beacon.
            let mut records = Vec::new();
            for (name, record) in [("txtAirPlay", Record::AirPlay), ("txtRAOP", Record::Raop)] {
                if request.target.contains(name) {
                    records.push(record);
                }
            }
            let body = info::beacon(&self.config.receiver, &records);
            return Response::ok().body(BINARY_TYPE, body);
        }
        let mirroring = self.peers.get(&id).is_some_and(|peer| peer.mirroring);
        debug!(
            "{id} /info: video is offered: {}",
            !mirroring && self.config.hls
        );
        let body = info::info(
            &self.config.receiver,
            &self.config.display,
            self.volume,
            mirroring,
        );
        Response::ok().body(BINARY_TYPE, body)
    }

    fn record(&self, record: Record) -> Response {
        Response::ok().body(BINARY_TYPE, info::record(&self.config.receiver, record))
    }

    fn fairplay(&mut self, id: ConnId, request: &Request) -> Response {
        let Some(peer) = self.peers.get_mut(&id) else {
            return Response::bad_request();
        };
        match peer.fairplay.handle(&request.body) {
            Ok(reply) => Response::ok().body("application/octet-stream", reply),
            Err(error) => {
                warn!("FairPlay: {error}");
                match error {
                    FairPlayError::Version(_) => status(501, "Not Implemented"),
                    _ => Response::bad_request(),
                }
            }
        }
    }

    fn pair_setup(&mut self, id: ConnId, request: &Request) -> Response {
        let peer = self.peers.get_mut(&id);
        match peer.map(|peer| peer.pairing.setup(&request.body)) {
            Some(Ok(key)) => Response::ok().body("application/octet-stream", key.to_vec()),
            _ => Response::bad_request().disconnect(),
        }
    }

    fn pair_verify(&mut self, id: ConnId, request: &Request) -> Response {
        let with_pin = matches!(self.config.auth, Auth::Pin(_));
        let Some(peer) = self.peers.get_mut(&id) else {
            return Response::bad_request();
        };
        let kind = "application/octet-stream";
        let result = match request.body.first() {
            Some(1) => match peer.pairing.verify_start(&request.body, with_pin) {
                // Some clients skip /pair-setup. They work without this step.
                Err(pairing::Error::OutOfOrder) => return Response::ok(),
                Err(error) => Err(error),
                Ok((key, reply)) => {
                    let known = peer.pairing.is_pin_paired(&key)
                        || self.host.is_registered(&BASE64_STANDARD.encode(key));
                    if with_pin && !known {
                        peer.pairing.reset_verify();
                        info!("a client that is not registered must type the PIN");
                        // An answer without a key, as that of UxPlay: the client goes on with
                        // `/pair-pin-start` on this same connection.
                        return Response::ok();
                    }
                    return Response::ok().body(kind, reply);
                }
            },
            Some(0) => peer.pairing.verify_finish(&request.body),
            _ => return Response::bad_request().disconnect(),
        };
        match result {
            Ok(()) => {
                peer.pair_verified = true;
                Response::ok().header("Content-Type", kind)
            }
            Err(pairing::Error::OutOfOrder) => Response::ok().header("Content-Type", kind),
            Err(error) => {
                warn!("pairing failed: {error}");
                peer.pairing.reset_verify();
                Response::ok().disconnect()
            }
        }
    }

    fn pin_start(&mut self) -> Response {
        let pin = match &self.config.auth {
            Auth::Pin(Some(pin)) => pin.clone(),
            _ => match random_pin() {
                Some(pin) => pin,
                None => return status(500, "Internal Server Error"),
            },
        };
        self.host.show_pin(&pin);
        self.pin = Some(pin);
        Response::ok()
    }

    fn pin_setup(&mut self, id: ConnId, request: &Request) -> Response {
        let refused = || status(470, "Client Authentication Failure").disconnect();
        let (Some(peer), Some(dict)) = (
            self.peers.get_mut(&id),
            parse_dictionary(&request.body).filter(|_| request.has_binary_plist()),
        ) else {
            return Response::bad_request().disconnect();
        };
        let data = |key: &str| dict.get(key).and_then(Value::as_data);
        if let (Some(method), Some(user)) = (
            plists::string(&dict, "method"),
            plists::string(&dict, "user"),
        ) {
            let pin = match &self.config.auth {
                Auth::Pin(Some(pin)) => Some(pin.clone()),
                _ => self.pin.take(),
            };
            let (Some(pin), "pin") = (pin, method) else {
                return status(403, "Forbidden").disconnect();
            };
            return match peer.pairing.pin_start(user, &pin) {
                Ok((salt, key)) => binary(dictionary([
                    ("pk", Value::Data(key)),
                    ("salt", Value::Data(salt)),
                ])),
                Err(_) => Response::bad_request().disconnect(),
            };
        }
        if let (Some(key), Some(proof)) = (data("pk"), data("proof")) {
            return match peer.pairing.pin_proof(key, proof) {
                Ok(proof) => binary(dictionary([("proof", Value::Data(proof.to_vec()))])),
                Err(error) => {
                    info!("pairing refused: {error}");
                    refused()
                }
            };
        }
        if let (Some(epk), Some(tag)) = (data("epk"), data("authTag")) {
            return match peer.pairing.pin_finish(epk, tag) {
                Ok((epk, tag)) => binary(dictionary([
                    ("epk", Value::Data(epk.to_vec())),
                    ("authTag", Value::Data(tag.to_vec())),
                ])),
                Err(_) => refused(),
            };
        }
        Response::bad_request().disconnect()
    }

    /// Checks the password. `Err` is the challenge for the client.
    fn authorize(
        &mut self,
        id: ConnId,
        request: &Request,
        device_id: &str,
    ) -> Result<(), Response> {
        let Auth::Password(fixed) = &self.config.auth else {
            return Ok(());
        };
        if self.peers.get(&id).is_some_and(|peer| peer.authenticated) {
            return Ok(());
        }
        let authorization = request.header("Authorization");
        let password = if let Some(password) = fixed {
            password.clone()
        } else {
            let replace = self.random_password.as_ref().is_none_or(|p| {
                p.attempts >= MAX_PASSWORD_ATTEMPTS
                    || (authorization.is_none() && p.device_id != device_id)
            });
            if replace {
                let failure = || status(500, "Internal Server Error");
                self.random_password = Some(RandomPassword {
                    password: random_pin().ok_or_else(failure)?,
                    device_id: device_id.to_owned(),
                    attempts: 0,
                });
            }
            let current = self.random_password.get_or_insert_default();
            if replace || authorization.is_none() {
                self.host.show_pin(&current.password);
            }
            current.password.clone()
        };
        let nonce = self.nonce.take();
        if let (Some(answer), Some(nonce)) = (authorization, nonce) {
            if digest::verify(&request.method, answer, &nonce, &password) {
                if let Some(peer) = self.peers.get_mut(&id) {
                    peer.authenticated = true;
                }
                self.random_password = None;
                return Ok(());
            }
            info!("wrong password");
            if let Some(random) = &mut self.random_password {
                random.attempts += 1;
            }
        }
        let nonce = digest::new_nonce().map_err(|_| status(500, "Internal Server Error"))?;
        let challenge = digest::challenge(&nonce);
        self.nonce = Some(nonce);
        Err(status(401, "Unauthorized").header("WWW-Authenticate", &challenge))
    }

    fn setup(&mut self, id: ConnId, request: &Request) -> Response {
        match self.try_setup(id, request) {
            Ok(response) | Err(response) => response,
        }
    }

    fn try_setup(&mut self, id: ConnId, request: &Request) -> Result<Response, Response> {
        let with_pin = matches!(self.config.auth, Auth::Pin(_));
        let dict = parse_dictionary(&request.body).ok_or_else(Response::bad_request)?;
        let peer = self.peers.get_mut(&id).ok_or_else(Response::bad_request)?;
        if with_pin && !peer.pair_verified {
            return Err(status(401, "Unauthorized"));
        }
        if let Some(mirroring) = dict
            .get("isScreenMirroringSession")
            .and_then(Value::as_boolean)
        {
            peer.mirroring = mirroring;
        } else if dict.contains_key("ekey") {
            // A new session on the connection of an old one.
            peer.mirroring = false;
        }
        let mut reply = plist::Dictionary::new();
        let data = |key: &str| dict.get(key).and_then(Value::as_data);
        if let (Some(iv), Some(wrapped)) = (data("eiv"), data("ekey")) {
            let timing = self.start_session(id, request, &dict, iv, wrapped)?;
            reply.insert("timingPort".into(), u64::from(timing).into());
            reply.insert("eventPort".into(), 0u64.into());
        }
        if let Some(streams) = dict.get("streams").and_then(Value::as_array) {
            let mut ready = Vec::new();
            for stream in streams.iter().take(4) {
                let stream = stream.as_dictionary().ok_or_else(Response::bad_request)?;
                let made = match plists::uint::<u64>(stream, "type") {
                    Some(110) => self.start_mirror(id, stream),
                    Some(96) => self.start_audio(id, stream),
                    kind => {
                        warn!("unknown stream type {kind:?}");
                        return Err(Response::bad_request().disconnect());
                    }
                };
                ready.push(Value::Dictionary(made.map_err(|error| {
                    warn!("cannot start a stream: {error}");
                    status(500, "Internal Server Error").disconnect()
                })?));
            }
            reply.insert("streams".into(), Value::Array(ready));
        }
        Ok(binary(reply))
    }

    /// First `SETUP`: keys and clock. Returns our timing port.
    fn start_session(
        &mut self,
        id: ConnId,
        request: &Request,
        dict: &plist::Dictionary,
        iv: &[u8],
        wrapped: &[u8],
    ) -> Result<u16, Response> {
        let text = |key: &str| plists::string(dict, key).unwrap_or_default().to_owned();
        let client = Client {
            device_id: text("deviceID"),
            name: text("name"),
            model: text("model"),
        };
        self.authorize(id, request, &client.device_id)?;
        if !self.host.admit(&client) {
            info!("client refused ({})", client.model);
            return Err(status(401, "Unauthorized"));
        }
        info!("connected: {}", client.model);
        let peer = self.peers.get_mut(&id).ok_or_else(Response::bad_request)?;
        if let Some((user, key)) = peer.pairing.pin_paired()
            && user == client.device_id
        {
            self.host.register(&BASE64_STANDARD.encode(key), &client);
        }

        let iv: Key = iv.try_into().map_err(|_| Response::bad_request())?;
        let wrapped = wrapped.try_into().map_err(|_| Response::bad_request())?;
        let key = peer.fairplay.unwrap_key(wrapped);
        let mut key = key.ok_or_else(Response::bad_request)?;
        let old_protocol = request
            .header("User-Agent")
            .is_some_and(|agent| agent.contains("AirMyPC"));
        if let Some(secret) = peer.pairing.shared_secret().filter(|_| !old_protocol) {
            key = pairing::hash_stream_key(&key, &secret);
        }
        if let Some(protocol) = plists::string(dict, "timingProtocol").filter(|p| *p != "NTP") {
            warn!("the client wants the timing protocol {protocol}; only NTP is supported");
        }
        // End the previous streams before their ports are used again.
        peer.streams = None;
        let clock = Arc::new(SyncClock::default());
        let port: u16 = plists::uint(dict, "timingPort").unwrap_or(0);
        let mut timing = None;
        if port != 0 {
            let local = with_port(peer.local, self.config.ports.timing);
            let remote = with_port(peer.remote, port);
            match Timing::start(local, remote, Arc::clone(&clock)) {
                Ok(started) => timing = Some(started),
                Err(error) => {
                    warn!("no timing: {error}");
                    return Err(status(500, "Internal Server Error").disconnect());
                }
            }
        }
        let timing_port = timing.as_ref().map_or(0, Timing::port);
        peer.streams = Some(Streams {
            key,
            iv,
            clock,
            mirror: None,
            audio: None,
            early: Vec::new(),
            _timing: timing,
        });
        Ok(timing_port)
    }

    fn start_mirror(
        &mut self,
        id: ConnId,
        stream: &plist::Dictionary,
    ) -> io::Result<plist::Dictionary> {
        let stream_id = Id(self.new_id());
        let peer = self.peers.get_mut(&id).ok_or(io::ErrorKind::NotFound)?;
        let streams = peer.streams.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        streams.mirror = None;
        // Sent as a signed or an unsigned number.
        let connection = stream.get("streamConnectionID").and_then(|value| {
            let signed = || value.as_signed_integer().map(i64::cast_unsigned);
            value.as_unsigned_integer().or_else(signed)
        });
        let link = Arc::clone(&peer.link);
        let mirror = Mirror::start(
            stream_id,
            with_port(peer.local, self.config.ports.mirror),
            mirror::Decoder::new(&streams.key, connection.unwrap_or(0)),
            Arc::clone(&streams.clock),
            Arc::clone(&self.player),
            Arc::clone(&self.config.dump),
            Box::new(move || link.close()),
        )?;
        let port = mirror.port();
        streams.mirror = Some(mirror);
        Ok(dictionary([
            ("dataPort", u64::from(port).into()),
            ("type", 110u64.into()),
        ]))
    }

    fn start_audio(
        &mut self,
        id: ConnId,
        stream: &plist::Dictionary,
    ) -> io::Result<plist::Dictionary> {
        let stream_id = Id(self.new_id());
        let peer = self.peers.get_mut(&id).ok_or(io::ErrorKind::NotFound)?;
        let streams = peer.streams.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        streams.audio = None;
        let ct = plists::uint(stream, "ct").unwrap_or(0);
        let codec = audio::Codec::from_ct(ct)
            .ok_or_else(|| io::Error::other(format!("unknown audio format {ct}")))?;
        let using_screen = stream.get("usingScreen").and_then(Value::as_boolean);
        let format = AudioFormat {
            codec,
            with_screen: using_screen.unwrap_or(false),
        };
        info!("sound: {format:?}");
        let setup = AudioSetup {
            data: with_port(peer.local, self.config.ports.audio_data),
            control: with_port(peer.local, self.config.ports.audio_control),
            client: with_port(
                peer.remote,
                plists::uint(stream, "controlPort").unwrap_or(0),
            ),
            format,
            key: streams.key,
            iv: streams.iv,
        };
        let audio = Audio::start(
            stream_id,
            &setup,
            Arc::clone(&streams.clock),
            Arc::clone(&self.player),
            Arc::clone(&self.config.dump),
        )?;
        let reply = dictionary([
            ("dataPort", u64::from(audio.data_port()).into()),
            ("controlPort", u64::from(audio.control_port()).into()),
            ("type", 96u64.into()),
        ]);
        streams.audio = Some(audio);
        let early = std::mem::take(&mut streams.early);
        self.player.set_volume(self.volume);
        for about in early {
            self.describe(about);
        }
        Ok(reply)
    }

    fn teardown(&mut self, id: ConnId, request: &Request) -> Response {
        let dict = parse_dictionary(&request.body).unwrap_or_default();
        let list = dict.get("streams").and_then(Value::as_array);
        let types: Vec<u64> = list
            .into_iter()
            .flatten()
            .filter_map(|s| plists::uint(s.as_dictionary()?, "type"))
            .collect();
        let response = Response::ok().header("Connection", "close");
        let Some(peer) = self.peers.get_mut(&id) else {
            return response;
        };
        if types.is_empty() {
            // The end of the session. An iPhone with iOS 27 also ends a video in this way; but
            // if the session was a mirror, this is its late end, and a video that has replaced
            // it must go on.
            let was_mirroring =
                peer.mirroring || peer.streams.as_ref().is_some_and(|s| s.mirror.is_some());
            peer.mirroring = false;
            if peer.streams.take().is_some_and(|s| s.audio.is_some()) {
                self.player.artwork(None);
            }
            let playing = self
                .current_video()
                .is_some_and(|v| matches!(self.player.video_state(v.id), VideoState::Playing(_)));
            if playing && !was_mirroring {
                let address = self.current_video().map(|video| video.address);
                self.ended = address.map(|address| (Instant::now(), address));
                self.forget_videos();
            }
        } else if let Some(streams) = &mut peer.streams {
            if types.contains(&96) {
                streams.audio = None;
                self.player.artwork(None);
            }
            if types.contains(&110) {
                streams.mirror = None;
            }
        }
        response
    }

    fn get_parameter(&self, request: &Request) -> Response {
        match request.header("Content-Type") {
            None => status(451, "Parameter not understood"),
            Some("text/parameters") if request.body.starts_with(b"volume") => {
                let text = format!("volume: {:9.6}\r\n", self.volume);
                Response::ok().body("text/parameters", text.into_bytes())
            }
            Some(_) => Response::ok(),
        }
    }

    fn set_parameter(&mut self, id: ConnId, request: &Request) -> Response {
        let Some(kind) = request.header("Content-Type") else {
            return status(451, "Parameter not understood");
        };
        let mut about = Vec::new();
        match kind {
            "text/parameters" => {
                let text = String::from_utf8_lossy(&request.body);
                for line in text.lines() {
                    let Some((name, value)) = line.split_once(": ") else {
                        continue;
                    };
                    match name {
                        "volume" => {
                            if let Ok(volume) = value.trim().parse::<f64>()
                                && volume.is_finite()
                            {
                                self.set_volume(volume);
                            }
                        }
                        "progress" => {
                            let mut times = value.trim().split('/').map(str::parse);
                            if let (Some(Ok(start)), Some(Ok(current)), Some(Ok(end))) =
                                (times.next(), times.next(), times.next())
                            {
                                about.push(About::Progress(start, current, end));
                            }
                        }
                        _ => debug!("unknown parameter {name}"),
                    }
                }
            }
            "image/jpeg" | "image/png" => about.push(About::Artwork(request.body.clone())),
            "application/x-dmap-tagged" => {
                about.extend(dmap::parse(&request.body).map(About::Track));
            }
            _ => {}
        }
        let streams = self.peers.get_mut(&id).and_then(|p| p.streams.as_mut());
        let Some(streams) = streams else {
            return Response::ok();
        };
        if streams.audio.is_some() {
            for new in about {
                self.describe(new);
            }
            return Response::ok();
        }
        // The client chose the music before it plays: only the last of each kind counts.
        for new in about {
            let kind = std::mem::discriminant(&new);
            streams
                .early
                .retain(|old| std::mem::discriminant(old) != kind);
            streams.early.push(new);
        }
        Response::ok()
    }

    fn describe(&self, about: About) {
        match about {
            About::Progress(start, now, end) => self.player.progress(start, now, end),
            About::Artwork(image) => self.player.artwork(Some(image)),
            About::Track(track) => self.player.metadata(track),
        }
    }

    fn set_volume(&mut self, volume: f64) {
        self.volume = if volume <= -144.0 {
            -144.0
        } else {
            volume.clamp(-30.0, 0.0)
        };
        self.player.set_volume(self.volume);
    }

    // ---- Video ----

    fn current_video(&self) -> Option<&Video> {
        let uuid = self.current.as_ref()?;
        self.videos.iter().find(|video| video.uuid == *uuid)
    }

    fn current_video_mut(&mut self) -> Option<&mut Video> {
        let uuid = self.current.as_ref()?;
        self.videos.iter_mut().find(|video| video.uuid == *uuid)
    }

    /// Stops the video and forgets the stored ones.
    fn forget_videos(&mut self) {
        if let Some(video) = self.current_video() {
            self.player.stop(video.id);
        }
        self.current = None;
        self.queued = None;
        self.videos.clear();
    }

    /// Queues a request for the client on the reversed connection.
    fn send_event(&mut self, request: Vec<u8>) {
        self.events.push_back(request);
        self.send_events();
    }

    fn send_events(&mut self) {
        while self.event_sent.is_none()
            && let Some(request) = self.events.pop_front()
        {
            let event = self.peers.values().find(|peer| peer.kind == Kind::Event);
            match event.map(|peer| peer.link.send(&request)) {
                Some(Ok(())) => self.event_sent = Some(Instant::now()),
                failed => {
                    warn!("cannot send a request to the client: {failed:?}");
                    self.events.clear();
                    // It could be the one for its playlist.
                    if let Some(video) = self.current_video_mut().filter(|v| !v.started) {
                        video.failed = true;
                    }
                }
            }
        }
    }

    /// The client answered the last request on the reversed connection.
    pub fn event_answered(&mut self, id: ConnId) {
        if self.kind(id) == Some(Kind::Event) {
            self.event_sent = None;
            self.send_events();
        }
    }

    fn change_rate(&mut self, rate: f64) {
        let player = Arc::clone(&self.player);
        let Some(video) = self.current_video_mut() else {
            return;
        };
        if rate > 0.0 {
            video.paused_at = None;
            video.moved_at = None;
            video.told = None;
        } else if video
            .moved_at
            .take()
            .is_some_and(|at| at.elapsed() < PAUSE_AFTER_SEEK)
        {
            debug!("this pause is part of the movement: the video goes on");
            // The client has just changed its button.
            self.tell_playing(None);
            return;
        } else {
            video.paused_at.get_or_insert_with(Instant::now);
        }
        player.set_rate(video.id, rate);
        self.tell_state();
    }

    /// A video that was playing goes on by itself after a movement, and the client is told.
    fn after_seek(&mut self, position: f64) {
        let player = Arc::clone(&self.player);
        let Some(video) = self.current_video_mut() else {
            return;
        };
        if video
            .paused_at
            .is_some_and(|at| at.elapsed() >= PAUSE_BEFORE_SEEK)
        {
            debug!("the video is moved and stays paused");
            return;
        }
        // The first pause is missing if the client believed that the video was paused.
        video.paused_at = None;
        video.moved_at = Some(Instant::now());
        player.set_rate(video.id, 1.0);
        self.tell_playing(Some(position));
    }

    /// Tells the client that the video plays, after something that changed its button.
    fn tell_playing(&mut self, position: Option<f64>) {
        let player = Arc::clone(&self.player);
        let Some(video) = self.current_video_mut() else {
            return;
        };
        let (duration, now) = match player.video_state(video.id) {
            VideoState::Playing(state) => (state.duration, state.position),
            _ => (0.0, 0.0),
        };
        let clock = Some((duration, position.unwrap_or(now)));
        let (uuid, session, number) = (&video.uuid, &video.session_id, video.number);
        let loading = fcup::state("loading", uuid, session, number, None);
        let playing = fcup::state("playing", uuid, session, number, clock);
        video.told = Some(("playing", Instant::now()));
        self.send_event(loading);
        self.send_event(playing);
    }

    /// Tells the client when the video begins to play, or is paused. A pause could be the start
    /// of a movement, so it waits.
    fn tell_state(&mut self) {
        let player = Arc::clone(&self.player);
        let busy = self.event_sent.is_some() || !self.events.is_empty();
        let Some(video) = self
            .current_video_mut()
            .filter(|v| v.started && !v.failed && v.finished.is_none())
        else {
            return;
        };
        let VideoState::Playing(state) = player.video_state(video.id) else {
            return;
        };
        let (name, clock) = match video.paused_at {
            Some(at) if at.elapsed() < PAUSE_BEFORE_SEEK => return,
            Some(_) => ("paused", None),
            None => ("playing", Some((state.duration, state.position))),
        };
        let again = video
            .told
            .filter(|(told, _)| *told == name)
            .map(|(_, at)| at.elapsed());
        // At the end only the events for the end may arrive.
        let near_end = state.duration > 0.0 && state.position + 1.0 >= state.duration;
        if again.is_some_and(|at| at < TELL_AGAIN || near_end || busy) {
            return;
        }
        video.told = Some((name, Instant::now()));
        let event = fcup::state(name, &video.uuid, &video.session_id, video.number, clock);
        self.send_event(event);
    }

    /// Tells the client when the video has played to its end, so that it goes on to the next one.
    fn check_end(&mut self) {
        let player = Arc::clone(&self.player);
        let Some(video) = self
            .current_video_mut()
            .filter(|v| v.started && !v.failed && v.finished.is_none())
        else {
            return;
        };
        let VideoState::Ended(duration) = player.video_state(video.id) else {
            return;
        };
        info!("the video played to its end: the client is told");
        video.finished = Some(duration);
        player.stop(video.id);
        let events = fcup::ended(&video.uuid, &video.session_id, video.number);
        let address = video.address;
        for event in events {
            self.send_event(event);
        }
        let extra = NEXT_VIDEO_TIMEOUT.saturating_sub(LEFTOVER_TIMEOUT);
        self.ended = Some((Instant::now() + extra, address));
        self.play_queued();
    }

    /// Whether there was a video in the queue, which begins now.
    fn play_queued(&mut self) -> bool {
        let Some((play, session_id, address)) = self.queued.take() else {
            return false;
        };
        info!("the next video begins");
        self.start_video(play, session_id, address)
    }

    fn airplay(&mut self, id: ConnId, request: &Request) -> Response {
        let target = request.target.as_str();
        let path = target.split_once('?').map_or(target, |(path, _)| path);
        match (request.method.as_str(), path) {
            ("GET", "/server-info") => {
                Response::ok().body(XML_TYPE, info::server_info(&self.config.receiver))
            }
            ("GET", "/playback-info") => self.playback_info(),
            ("POST", "/reverse") => self.reverse(id),
            ("POST", "/play") => self.play(id, request),
            ("POST", "/action") => self.action(id, request),
            ("POST", "/scrub") => {
                let player = Arc::clone(&self.player);
                if let (Some(video), Some(position)) =
                    (self.current_video_mut(), query(target, "position"))
                {
                    let position = position.max(0.0);
                    if video.finished.is_some() {
                        debug!("the video has ended: it is not moved");
                    } else if video.started {
                        player.seek(video.id, position);
                        self.after_seek(position);
                    } else {
                        // Its playlists are not here yet.
                        video.start = position;
                    }
                }
                empty()
            }
            ("POST", "/rate") => {
                if let (Some(video), Some(rate)) =
                    (self.current_video_mut(), query(target, "value"))
                {
                    if video.finished.is_some() {
                        debug!("the video has ended: its rate stays");
                    } else if video.started {
                        self.change_rate(rate);
                    } else {
                        video.paused = rate <= 0.0;
                    }
                }
                empty()
            }
            ("POST", "/stop") => {
                let session_id = self.peers.get(&id).and_then(|p| p.session_id.as_deref());
                if let Some(video) = self.current_video() {
                    if session_id != Some(video.session_id.as_str()) {
                        info!("/stop from an old session: the new video goes on");
                        return empty();
                    }
                    self.player.stop(video.id);
                    self.ended = Some((Instant::now(), video.address));
                }
                self.current = None;
                self.queued = None;
                empty()
            }
            ("POST", "/getProperty") => empty(),
            ("PUT", "/setProperty") => {
                let name = target.split_once('?').map_or("", |(_, name)| name);
                match name {
                    "actionAtItemEnd"
                    | "selectedMediaArray"
                    | "reverseEndTime"
                    | "forwardEndTime"
                    | "interstitialEvents"
                    | "textMarkupArray"
                    | "isInterestedInDateRange" => Response::ok().body(XML_TYPE, fcup::no_error()),
                    _ => empty(),
                }
            }
            ("POST", "/fp-setup2") => status(421, "Misdirected Request"),
            _ => unknown(request),
        }
    }

    fn reverse(&mut self, id: ConnId) -> Response {
        // The client has only one of these. If it opens another one, the old one is dead.
        for (other, peer) in &self.peers {
            if *other != id && peer.kind == Kind::Event {
                peer.link.close();
            }
        }
        self.peers
            .retain(|other, peer| *other == id || peer.kind != Kind::Event);
        if let Some(peer) = self.peers.get_mut(&id) {
            peer.kind = Kind::Event;
        }
        self.events.clear();
        self.event_sent = None;
        status(101, "Switching Protocols")
            .header("Connection", "Upgrade")
            .header("Upgrade", "PTTH/1.0")
    }

    fn playback_info(&mut self) -> Response {
        self.check_end();
        let Some(video) = self.current_video() else {
            return empty();
        };
        if let Some(duration) = video.finished {
            // Until the client goes on.
            let state = Playback {
                duration,
                position: duration,
                rate: 1.0,
                ready: true,
                buffer_empty: true,
                buffer_full: false,
                seekable: (0.0, duration),
            };
            return Response::ok().body(XML_TYPE, fcup::playback_info(&state));
        }
        let paused = video.paused_at.is_some();
        let state = if video.failed {
            VideoState::Finished
        } else if video.started {
            self.player.video_state(video.id)
        } else {
            VideoState::Loading
        };
        match state {
            VideoState::Loading => empty(),
            VideoState::Playing(mut state) => {
                // The player needs a moment to obey, and the client would change its button back.
                state.rate = if paused { 0.0 } else { 1.0 };
                Response::ok().body(XML_TYPE, fcup::playback_info(&state))
            }
            VideoState::Ended(_) | VideoState::Finished => {
                info!("the video ended");
                self.forget_videos();
                empty().disconnect()
            }
        }
    }

    fn play(&mut self, id: ConnId, request: &Request) -> Response {
        let refused = || Response::bad_request().disconnect();
        let peer = self.peers.get(&id);
        let Some((session_id, address)) =
            peer.and_then(|p| Some((p.session_id.clone()?, p.remote.ip())))
        else {
            return refused();
        };
        let play = Play::parse(&request.body).filter(|_| request.has_binary_plist());
        let Some(play) = play else {
            warn!("/play without a valid property list");
            return refused();
        };
        info!(
            "video from {}",
            play.client.as_deref().unwrap_or("the client")
        );
        let scheme = play.location.split(':').next().unwrap_or_default();
        debug!(
            "{id} the video comes by {scheme:.8}, from {:.1} s",
            play.start
        );
        if self.start_video(play, session_id, address) {
            empty()
        } else {
            refused()
        }
    }

    /// Starts a video in place of the current one. False if its address cannot be used.
    fn start_video(&mut self, play: Play, session_id: String, address: IpAddr) -> bool {
        let player_id = Id(self.new_id());
        self.ended = None;
        self.queued = None;
        let number = 2 * self.plays + 1;
        self.plays += 1;

        // A video that an advertisement interrupted: its playlists are here.
        if let Some(video) = self
            .videos
            .iter_mut()
            .find(|v| v.uuid == play.uuid && v.started && !v.failed && v.finished.is_none())
        {
            video.id = player_id;
            video.session_id = session_id;
            video.address = address;
            video.number = number;
            video.paused_at = None;
            video.moved_at = None;
            video.told = None;
            let start = video.resume.unwrap_or(video.start);
            self.player.play(video.id, &video.location, start);
            self.current = Some(play.uuid);
            return true;
        }

        let direct = ["http://", "https://"]
            .iter()
            .any(|scheme| play.location.starts_with(scheme));
        let local = format!("http://localhost:{}/{}", self.port, player_id.0);
        let playlists = if direct {
            None
        } else {
            let Some(playlists) = Playlists::new(&play.location, local) else {
                warn!("this kind of video is not supported");
                return false;
            };
            Some(playlists)
        };
        let keep = |v: &Video| {
            let duration = v.playlists.as_ref().map_or(0.0, Playlists::duration);
            v.uuid != play.uuid && duration >= MIN_KEPT_DURATION
        };
        self.videos.retain(keep);
        if self.videos.len() >= MAX_VIDEOS {
            self.videos.remove(0);
        }
        let location = playlists
            .as_ref()
            .map_or_else(|| play.location.clone(), Playlists::local_location);
        self.videos.push(Video {
            id: player_id,
            uuid: play.uuid.clone(),
            location,
            session_id,
            address,
            playlists,
            start: play.start,
            paused: false,
            resume: None,
            requests: 0,
            started: false,
            failed: false,
            finished: None,
            retries: 0,
            number,
            paused_at: None,
            moved_at: None,
            told: None,
        });
        // The player still has the previous video, if any, until this one can be played.
        self.current = Some(play.uuid);
        let next = if direct {
            Next::Play
        } else {
            Next::Fetch(play.location)
        };
        self.advance(next);
        true
    }

    /// Next step in the preparation of the current video.
    fn advance(&mut self, next: Next) {
        let player = Arc::clone(&self.player);
        let Some(video) = self.current_video_mut() else {
            return;
        };
        match next {
            Next::Play if !video.started => {
                video.started = true;
                player.play(video.id, &video.location, video.start);
                if video.paused {
                    video.paused_at = Some(Instant::now());
                    player.set_rate(video.id, 0.0);
                }
            }
            Next::Play => {}
            Next::Fetch(uri) => {
                video.requests += 1;
                let request = fcup::request(&uri, &video.session_id, video.requests);
                self.send_event(request);
            }
        }
    }

    fn action(&mut self, id: ConnId, request: &Request) -> Response {
        let action = Action::parse(&request.body).filter(|_| request.has_binary_plist());
        let Some(action) = action else {
            return Response::bad_request();
        };
        let peer = self.peers.get(&id);
        let session_id = peer.and_then(|p| p.session_id.as_deref());
        let address = peer.map(|p| p.remote.ip());
        let (limits, languages) = (self.config.limits, self.config.languages.clone());
        let uuid = self.current.clone();
        let video = self
            .videos
            .iter_mut()
            .find(|v| Some(&v.uuid) == uuid.as_ref());
        let video = video.filter(|v| Some(v.session_id.as_str()) == session_id);
        match action {
            Action::Remove { uuid } => {
                // With another answer an iPhone waits for ever, and with this one it goes on.
                let Some(video) = video else {
                    info!("there is no video to remove");
                    return Response::bad_request();
                };
                if video.uuid == uuid && video.finished.is_some() {
                    // It has been told that it ended.
                    self.current = None;
                } else if video.uuid == uuid {
                    if let VideoState::Playing(state) = self.player.video_state(video.id) {
                        // 0 is also what the player says when it does not know.
                        video.resume = Some(state.position).filter(|p| *p > 0.0);
                    }
                    self.player.stop(video.id);
                    self.ended = Some((Instant::now(), video.address));
                    self.current = None;
                    self.play_queued();
                } else {
                    debug!("the video to remove is not the current one");
                }
            }
            Action::Insert(play) => {
                let (Some(session_id), Some(address)) = (session_id.map(str::to_owned), address)
                else {
                    return Response::bad_request();
                };
                if video.is_some_and(|v| !v.failed && v.finished.is_none()) {
                    info!("the client queues a video");
                    self.queued = Some((play, session_id, address));
                } else {
                    info!("the client inserts a video");
                    if !self.start_video(play, session_id, address) {
                        return Response::bad_request();
                    }
                }
            }
            Action::Playlist { uri, text } => {
                let Some(lists) = video.and_then(|v| v.playlists.as_mut()) else {
                    return Response::bad_request();
                };
                let Some(next) = lists.store(&uri, &text, limits.as_ref(), &languages) else {
                    warn!("unexpected or invalid playlist");
                    return Response::bad_request();
                };
                self.advance(next);
            }
            Action::Failed { uri, status } => {
                warn!("the client could not get a playlist (status {status})");
                let Some(video) = video else {
                    return Response::bad_request();
                };
                if video.retries < PLAYLIST_RETRIES && !video.started {
                    video.retries += 1;
                    self.advance(Next::Fetch(uri));
                    return empty();
                }
                match video.playlists.as_mut().and_then(|lists| lists.skip(&uri)) {
                    Some(next) => self.advance(next),
                    None => video.failed = true,
                }
            }
            Action::Unknown(kind) => info!("unknown action {kind}"),
        }
        empty()
    }

    /// Playlists for our own player.
    fn local(&mut self, request: &Request) -> Response {
        if request.header("Upgrade").is_some() {
            return empty();
        }
        let found = (request.method == "GET")
            .then(|| {
                let path = request.target.strip_prefix('/')?;
                let (id, _) = path.split_once('/')?;
                let prefix = format!("http://localhost:{}/{id}/", self.port);
                let video = self
                    .videos
                    .iter()
                    .find(|v| v.location.starts_with(&prefix))?;
                video.playlists.as_ref()?.get(path.strip_prefix(id)?)
            })
            .flatten();
        let Some(text) = found else {
            debug!("the player asked for a playlist that is not here");
            return Response {
                explicit_length: true,
                ..status(404, "Not Found")
            };
        };
        Response::ok()
            .header("Access-Control-Allow-Headers", "Content-type")
            .header("Access-Control-Allow-Origin", "*")
            .body("application/x-mpegURL; charset=utf-8", text.into_bytes())
    }
}

/// Status 200 without contents.
fn empty() -> Response {
    Response {
        explicit_length: true,
        ..Response::ok()
    }
}

fn with_port(mut address: SocketAddr, port: u16) -> SocketAddr {
    address.set_port(port);
    address
}

/// Four digits.
fn random_pin() -> Option<String> {
    let number = u32::from_be_bytes(crypto::random().ok()?);
    Some(format!("{:04}", number % 10_000))
}

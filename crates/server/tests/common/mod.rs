//! A server with a player that only takes notes.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uxplay_protocol::dmap::Track;
use uxplay_protocol::hls::Languages;
use uxplay_protocol::info::Display;
use uxplay_protocol::mirror::{Codec, Geometry};
use uxplay_protocol::pairing::Identity;
use uxplay_protocol::service::{Access, Features, Receiver};
use uxplay_server::Server;
use uxplay_server::player::{
    AudioFeed, AudioFormat, Client, Closed, Frame, Host, Id, Player, Sound, VideoFeed, VideoState,
};
use uxplay_server::session::{Auth, Config, StreamPorts};

#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    OpenVideo(Id, Geometry),
    Resize(Geometry),
    Frame(Vec<u8>, u64),
    Pause(bool),
    OpenAudio(Id, AudioFormat),
    Sound(Vec<u8>, u64, bool),
    Close(Id),
    Flush,
    Volume(f64),
    Play(Id, String, f64),
    Stop(Id),
    Clients(usize),
    Seek(f64),
    Rate(f64),
    Metadata(String),
    Artwork(Option<usize>),
    Progress(u32, u32, u32),
    Pin(String),
    Register(String),
    Released,
    RemoteControl(Option<String>),
}

#[derive(Default)]
pub struct Notes {
    pub list: Mutex<Vec<Note>>,
    pub state: Mutex<VideoState>,
    /// The only registered key, if there is a register.
    pub registered: Mutex<Option<String>>,
    /// Whether the sound card is broken.
    pub mute: AtomicBool,
}

impl Notes {
    fn add(&self, note: Note) {
        self.list.lock().unwrap().push(note);
    }

    /// Waits until a note satisfies the condition, and returns what it gives.
    pub fn wait<T>(&self, what: &str, mut find: impl FnMut(&Note) -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(found) = self.list.lock().unwrap().iter().find_map(&mut find) {
                return found;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "no {what} in {:?}",
                self.list.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn has(&self, find: impl Fn(&Note) -> bool) -> bool {
        self.list.lock().unwrap().iter().any(find)
    }

    pub fn clear(&self) {
        self.list.lock().unwrap().clear();
    }
}

struct Feed(Arc<Notes>);

impl VideoFeed for Feed {
    fn push(&mut self, frame: Frame) -> Result<(), Closed> {
        self.0.add(Note::Frame(frame.data, frame.time));
        Ok(())
    }
    fn resize(&mut self, geometry: Geometry) {
        self.0.add(Note::Resize(geometry));
    }
}

impl AudioFeed for Feed {
    fn push(&mut self, sound: Sound) -> Result<(), Closed> {
        self.0
            .add(Note::Sound(sound.data, sound.time, sound.discontinuity));
        Ok(())
    }
}

pub struct Recorder(pub Arc<Notes>);

impl Player for Recorder {
    fn open_video(&self, id: Id, _: Codec, geometry: Geometry) -> Option<Box<dyn VideoFeed>> {
        self.0.add(Note::OpenVideo(id, geometry));
        Some(Box::new(Feed(Arc::clone(&self.0))))
    }
    fn open_audio(&self, id: Id, format: AudioFormat) -> Option<Box<dyn AudioFeed>> {
        self.0.add(Note::OpenAudio(id, format));
        if self.0.mute.load(Ordering::Relaxed) {
            return None;
        }
        Some(Box::new(Feed(Arc::clone(&self.0))))
    }
    fn close_stream(&self, id: Id) {
        self.0.add(Note::Close(id));
    }
    fn pause_stream(&self, _: Id, paused: bool) {
        self.0.add(Note::Pause(paused));
    }
    fn flush_audio(&self, _: Id) {
        self.0.add(Note::Flush);
    }
    fn set_volume(&self, db: f64) {
        self.0.add(Note::Volume(db));
    }
    fn play(&self, id: Id, url: &str, start: f64) {
        self.0.add(Note::Play(id, url.into(), start));
    }
    fn stop(&self, id: Id) {
        self.0.add(Note::Stop(id));
    }
    fn seek(&self, _: Id, position: f64) {
        self.0.add(Note::Seek(position));
    }
    fn set_rate(&self, _: Id, rate: f64) {
        self.0.add(Note::Rate(rate));
    }
    fn video_state(&self, _: Id) -> VideoState {
        *self.0.state.lock().unwrap()
    }
    fn set_clients(&self, count: usize) {
        self.0.add(Note::Clients(count));
    }
    fn metadata(&self, track: Track) {
        self.0.add(Note::Metadata(track.to_string()));
    }
    fn artwork(&self, image: Option<Vec<u8>>) {
        self.0.add(Note::Artwork(image.map(|i| i.len())));
    }
    fn progress(&self, start: u32, current: u32, end: u32) {
        self.0.add(Note::Progress(start, current, end));
    }
}

impl Host for Recorder {
    fn admit(&self, client: &Client) -> bool {
        client.name != "Blocked"
    }
    fn show_pin(&self, pin: &str) {
        self.0.add(Note::Pin(pin.into()));
    }
    fn is_registered(&self, key: &str) -> bool {
        let registered = self.0.registered.lock().unwrap();
        registered.as_deref().is_none_or(|k| k == key)
    }
    fn register(&self, key: &str, _: &Client) {
        *self.0.registered.lock().unwrap() = Some(key.into());
        self.0.add(Note::Register(key.into()));
    }
    fn remote_control(&self, ids: Option<(&str, &str)>) {
        let text = ids.map(|(dacp, remote)| format!("{dacp} {remote}"));
        self.0.add(Note::RemoteControl(text));
    }
    fn release_client(&self) {
        self.0.add(Note::Released);
    }
}

pub struct Setup {
    pub server: Server,
    pub address: SocketAddr,
    pub notes: Arc<Notes>,
}

pub fn config(hls: bool, auth: Auth) -> Config {
    let identity = Identity::from_device_id("02:00:5E:10:20:30");
    let (access, pairing) = match auth {
        Auth::Open => (Access::Open, false),
        Auth::Pin(_) => (Access::Pin, true),
        Auth::Password(_) => (Access::Password, false),
    };
    Config {
        receiver: Receiver {
            name: "Prueba servidor".into(),
            device_id: "02:00:5E:10:20:30".parse().unwrap(),
            public_key: identity.public_key(),
            features: Features::new(hls, false, pairing),
            access,
        },
        identity,
        display: Display {
            width: 1920,
            height: 1080,
            refresh_rate: 60,
            max_fps: 30,
            overscanned: false,
        },
        hls,
        limits: Some("AVC:1080;HEVC:0;VP9:0;AV1:0".parse().unwrap()),
        languages: Languages {
            system: vec!["es".into()],
            ..Languages::default()
        },
        auth,
        allow_takeover: false,
        audio_latency: Duration::from_millis(250),
        ports: StreamPorts::default(),
        timeout: Some(Duration::from_secs(15)),
        volume: 0.0,
    }
}

/// Starts a server on its own block of fixed ports between 7300 and 7399, skipping those that
/// another program is using.
pub fn start(config: Config) -> Setup {
    start_at(IpAddr::V4(Ipv4Addr::LOCALHOST), config)
}

pub fn start_at(local: IpAddr, mut config: Config) -> Setup {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let is_free = |port: &u16| {
        (*port..port + 5).all(|p| {
            // This covers both families.
            TcpListener::bind((Ipv6Addr::UNSPECIFIED, p)).is_ok()
                && UdpSocket::bind((Ipv6Addr::UNSPECIFIED, p)).is_ok()
        })
    };
    let port = std::iter::repeat_with(|| 7300 + 5 * (NEXT.fetch_add(1, Ordering::Relaxed) % 20))
        .take(100)
        .find(is_free)
        .unwrap();
    config.ports = StreamPorts {
        mirror: port + 1,
        timing: port + 2,
        audio_control: port + 3,
        audio_data: port + 4,
    };
    let notes = Arc::new(Notes::default());
    let player = Arc::new(Recorder(Arc::clone(&notes)));
    let host = Arc::new(Recorder(Arc::clone(&notes)));
    let server = Server::start(config, &[local], port, player, host).unwrap();
    Setup {
        address: SocketAddr::new(local, server.port()),
        server,
        notes,
    }
}

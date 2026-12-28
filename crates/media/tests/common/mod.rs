//! The real server and the real player, with a simulated phone and sinks that take notes.

pub mod sink;

use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app::AppSink;
use sink::Shown;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uxplay_media::{Event, GstPlayer, Options};
use uxplay_protocol::hls::Languages;
use uxplay_protocol::info::Display;
use uxplay_protocol::pairing::Identity;
use uxplay_protocol::service::{Access, DeviceId, Features, Receiver};
use uxplay_server::Server;
use uxplay_server::player::Host;
use uxplay_server::session::{Auth, Config, StreamPorts};

struct Anyone;
impl Host for Anyone {}

pub struct Setup {
    // The server ends before the player.
    server: Server,
    _player: Arc<GstPlayer>,
    pub address: SocketAddr,
    pub events: Arc<Mutex<Vec<Event>>>,
    pub picture: String,
    pub sound: String,
}

impl Setup {
    /// What the program does when the window is closed.
    // Only the tests of the window use it.
    #[allow(dead_code)]
    pub fn close_clients(&self) {
        self.server.close_clients();
    }

    pub fn pictures(&self) -> Vec<Shown> {
        sink::shown(&self.picture)
    }

    pub fn sounds(&self) -> Vec<Shown> {
        sink::shown(&self.sound)
    }

    pub fn clear(&self) {
        sink::clear(&self.picture);
        sink::clear(&self.sound);
    }

    /// Waits for a picture that is white (the mirror) or black (the video).
    pub fn wait_for(&self, white: bool) {
        wait(if white { "the mirror" } else { "the video" }, || {
            self.pictures()
                .last()
                .is_some_and(|p| (p.level > 128) == white)
        });
    }
}

pub fn wait(what: &str, mut condition: impl FnMut() -> bool) {
    wait_up_to(Duration::from_secs(15), what, &mut condition);
}

pub fn wait_up_to(limit: Duration, what: &str, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < limit, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// `change` can modify the options of the player.
pub fn start(change: impl FnOnce(&mut Options)) -> Setup {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    static TAG: AtomicU32 = AtomicU32::new(0);
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init();
    sink::register();
    let tag = TAG.fetch_add(1, Ordering::Relaxed);
    let (picture, sound) = (format!("picture{tag}"), format!("sound{tag}"));
    let mut options = Options {
        title: "Prueba".into(),
        video_sink: Some(format!("pruebasink tag={picture}")),
        audio_sink: Some(format!("pruebasink tag={sound}")),
        decoder: "avdec_h264".into(),
        ..Options::default()
    };
    change(&mut options);
    let events = Arc::new(Mutex::new(Vec::new()));
    let notes = Arc::clone(&events);
    let player = GstPlayer::start(options, move |event| notes.lock().unwrap().push(event));
    let player = Arc::new(player.unwrap());

    let local = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let is_free = |port: &u16| {
        (*port..port + 5).all(|p| {
            TcpListener::bind((Ipv4Addr::UNSPECIFIED, p)).is_ok()
                && UdpSocket::bind((Ipv4Addr::UNSPECIFIED, p)).is_ok()
        })
    };
    let port = std::iter::repeat_with(|| 7300 + 5 * (NEXT.fetch_add(1, Ordering::Relaxed) % 20))
        .take(100)
        .find(is_free)
        .unwrap();
    let device_id = DeviceId([2, 0, 0, 0, 0x73, 1]);
    let identity = Identity::from_device_id(&device_id.to_string());
    let config = Config {
        receiver: Receiver {
            name: "Prueba".into(),
            device_id,
            public_key: identity.public_key(),
            features: Features::new(true, false, false),
            access: Access::Open,
        },
        identity,
        display: Display {
            width: 1920,
            height: 1080,
            refresh_rate: 60,
            max_fps: 30,
            overscanned: false,
        },
        hls: true,
        limits: Some("AVC:1080;HEVC:0;VP9:0;AV1:0".parse().unwrap()),
        languages: Languages::default(),
        auth: Auth::Open,
        allow_takeover: false,
        audio_latency: Duration::from_millis(250),
        ports: StreamPorts {
            mirror: port + 1,
            timing: port + 2,
            audio_control: port + 3,
            audio_data: port + 4,
        },
        timeout: Some(Duration::from_secs(15)),
        volume: 0.0,
        dump: Arc::default(),
    };
    let as_player: Arc<dyn uxplay_server::player::Player> = player.clone();
    let server = Server::start(config, &[local], port, as_player, Arc::new(Anyone)).unwrap();
    Setup {
        address: SocketAddr::new(local, server.port()),
        server,
        _player: player,
        events,
        picture,
        sound,
    }
}

/// Runs a pipeline that ends by itself, and returns what arrives at its `appsink name=out`.
fn produce(description: &str) -> Vec<Vec<u8>> {
    gst::init().unwrap();
    let pipeline = gst::parse::launch(description).unwrap();
    let pipeline = pipeline.downcast::<gst::Pipeline>().unwrap();
    let out = pipeline.by_name("out").unwrap();
    let out = out.downcast::<AppSink>().unwrap();
    out.set_sync(false);
    pipeline.set_state(gst::State::Playing).unwrap();
    let mut all = Vec::new();
    while let Ok(sample) = out.pull_sample() {
        let buffer = sample.buffer().unwrap().map_readable().unwrap();
        all.push(buffer.to_vec());
    }
    pipeline.set_state(gst::State::Null).unwrap();
    all
}

/// An encoded film in one colour, like the mirror of a phone: only the first frame is a key
/// frame.
pub struct Film {
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    /// The NAL units with picture data, for each frame.
    pub frames: Vec<Vec<Vec<u8>>>,
}

pub fn film(width: u16, height: u16, frames: u32, key_interval: u32) -> Film {
    let units = produce(&format!(
        "videotestsrc pattern=white num-buffers={frames} ! \
         video/x-raw,format=I420,width={width},height={height},framerate=30/1 ! \
         x264enc speed-preset=ultrafast tune=zerolatency key-int-max={key_interval} ! \
         h264parse config-interval=-1 ! video/x-h264,stream-format=byte-stream,alignment=au ! \
         appsink name=out"
    ));
    let mut film = Film {
        sps: Vec::new(),
        pps: Vec::new(),
        frames: Vec::new(),
    };
    for unit in units {
        let mut frame = Vec::new();
        for nal in split(&unit) {
            match nal[0] & 31 {
                7 => film.sps = nal,
                8 => film.pps = nal,
                1 | 5 => frame.push(nal),
                _ => {}
            }
        }
        film.frames.push(frame);
    }
    assert_eq!(film.frames.len(), frames as usize);
    film
}

/// The NAL units of an Annex B stream.
fn split(data: &[u8]) -> Vec<Vec<u8>> {
    let mut starts: Vec<usize> = data
        .windows(3)
        .enumerate()
        .filter(|(_, w)| *w == [0, 0, 1])
        .map(|(at, _)| at)
        .collect();
    starts.push(data.len());
    starts
        .windows(2)
        .map(|pair| {
            let mut nal = &data[pair[0] + 3..pair[1]];
            while let Some((0, rest)) = nal.split_last() {
                nal = rest;
            }
            nal.to_vec()
        })
        .collect()
}

impl Film {
    pub fn units(&self, frame: usize) -> Vec<&[u8]> {
        self.frames[frame].iter().map(Vec::as_slice).collect()
    }
}

/// A tone of 440 Hz in ALAC packets of 352 samples, which are not compressed.
pub fn music(packets: u32) -> Vec<Vec<u8>> {
    let packet = |number: u32| {
        // A stereo pair (1), 16 bits that are 0, and a 1: not compressed.
        let mut bits: Vec<bool> = vec![false, false, true];
        bits.extend([false; 19]);
        bits.push(true);
        for sample in 0..352 {
            let time = f64::from(number * 352 + sample) / 44100.0;
            let value = (16000.0 * (time * 440.0 * std::f64::consts::TAU).sin()) as i16;
            for _ in 0..2 {
                bits.extend((0..16).rev().map(|bit| value >> bit & 1 == 1));
            }
        }
        // End.
        bits.extend([true; 3]);
        let byte = |bits: &[bool]| {
            let padded = bits.iter().copied().chain(std::iter::repeat(false)).take(8);
            padded.fold(0, |byte, bit| byte << 1 | u8::from(bit))
        };
        bits.chunks(8).map(byte).collect()
    };
    (0..packets).map(packet).collect()
}

/// A web server with files.
pub struct Web {
    pub address: SocketAddr,
    pub files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    pub requests: Arc<Mutex<Vec<String>>>,
    /// Files that stop in the middle, once, for some time.
    pub breaks: Arc<Mutex<HashMap<String, Duration>>>,
}

impl Web {
    pub fn start(files: HashMap<String, Vec<u8>>) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let web = Self {
            address: listener.local_addr().unwrap(),
            files: Arc::new(Mutex::new(files)),
            requests: Arc::default(),
            breaks: Arc::default(),
        };
        let (files, requests) = (web.files.clone(), web.requests.clone());
        let breaks = web.breaks.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (files, requests) = (files.clone(), requests.clone());
                let breaks = breaks.clone();
                std::thread::spawn(move || {
                    let mut stream = stream.unwrap();
                    let mut data = Vec::new();
                    let mut byte = [0];
                    while !data.ends_with(b"\r\n\r\n") {
                        match stream.read(&mut byte) {
                            Ok(1) => data.push(byte[0]),
                            _ => return,
                        }
                    }
                    let text = String::from_utf8(data).unwrap();
                    let path = text.split(' ').nth(1).unwrap().to_owned();
                    let file = files.lock().unwrap().get(&path).cloned();
                    requests.lock().unwrap().push(path.clone());
                    let (status, body) = match file {
                        Some(body) => ("200 OK", body),
                        None => ("404 Not Found", b"<html>No</html>".to_vec()),
                    };
                    let kind = match path.rsplit('.').next() {
                        Some("m3u8") => "application/x-mpegURL",
                        Some("ts") => "video/mp2t",
                        _ => "text/html",
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
                         Connection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let (start, end) = body.split_at(body.len() / 2);
                    let _ = stream.write_all(start);
                    let pause = breaks.lock().unwrap().remove(&path);
                    std::thread::sleep(pause.unwrap_or_default());
                    let _ = stream.write_all(end);
                });
            }
        });
        web
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }
}

pub const SEGMENT_SECONDS: u32 = 2;

/// A black film with a tone, cut into MPEG-TS segments of two seconds. In each one the
/// continuity counters begin anywhere, as in those of YouTube.
pub fn web_film(segments: u32) -> Web {
    let folder = std::env::temp_dir().join(format!(
        "uxplay-rs-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let place = folder.display();
    gst::init().unwrap();
    let frames = segments * SEGMENT_SECONDS * 30;
    let sounds = segments * SEGMENT_SECONDS * 44100 / 1024;
    let pipeline = gst::parse::launch(&format!(
        "videotestsrc pattern=black num-buffers={frames} ! \
         video/x-raw,format=I420,width=320,height=180,framerate=30/1 ! \
         x264enc speed-preset=ultrafast tune=zerolatency key-int-max=60 ! \
         h264parse ! hlssink2 name=out target-duration={SEGMENT_SECONDS} max-files=0 \
         playlist-length=0 location={place}/s%d.ts playlist-location={place}/list.m3u8 \
         audiotestsrc num-buffers={sounds} samplesperbuffer=1024 volume=0.5 ! \
         audio/x-raw,rate=44100,channels=2 ! avenc_aac ! aacparse ! out.audio"
    ))
    .unwrap();
    pipeline.set_state(gst::State::Playing).unwrap();
    let bus = pipeline.bus().unwrap();
    let kinds = [gst::MessageType::Eos, gst::MessageType::Error];
    let end = bus.timed_pop_filtered(gst::ClockTime::from_seconds(60), &kinds);
    assert_eq!(end.unwrap().type_(), gst::MessageType::Eos);
    pipeline.set_state(gst::State::Null).unwrap();
    let mut files = HashMap::new();
    for number in 0..segments {
        let mut data = std::fs::read(folder.join(format!("s{number}.ts"))).unwrap();
        for packet in data.as_chunks_mut::<188>().0 {
            let counter = u32::from(packet[3]) + 5 * number;
            packet[3] = packet[3] & 0xf0 | u8::try_from(counter % 16).unwrap();
        }
        files.insert(format!("/s{number}.ts"), data);
    }
    std::fs::remove_dir_all(&folder).unwrap();
    let web = Web::start(files);
    let mut list = format!(
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{SEGMENT_SECONDS}\n\
         #EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n"
    );
    for number in 0..segments {
        let url = web.url(&format!("/s{number}.ts"));
        list += &format!("#EXTINF:{SEGMENT_SECONDS}.0,\n{url}\n");
    }
    list += "#EXT-X-ENDLIST\n";
    web.files
        .lock()
        .unwrap()
        .insert("/list.m3u8".into(), list.into_bytes());
    web
}
